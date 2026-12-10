use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use jiff::Timestamp;
use proptest::prelude::*;
use tempfile::TempDir;
use tokonomi_core::blob::{BlobError, ChunkBlobStore};
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent, compute_event_id, sha256_hex};
use tokonomi_core::trace::{blob_key, compute_source_hash};
use tokonomi_store::error::StoreError;
use tokonomi_store::store::{SourceCursor, TraceCursor};
use tokonomi_store::unified::{NewLocalTraceChunk, TokonomiStore};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const LEGACY_LOCAL_V1_SQL: &str =
    include_str!("../migrations/2026-12-09-000000_create_local_store/up.sql");
const LEGACY_LOCAL_V2_SQL: &str =
    include_str!("../migrations/2026-12-10-000000_add_trace_cursors_and_session_links/up.sql");

#[derive(Debug, Default)]
struct MemBlobStore {
    blobs: Mutex<BTreeMap<String, Vec<u8>>>,
}

impl ChunkBlobStore for MemBlobStore {
    fn put(&self, key: &str, bytes: &[u8]) -> Result<(), BlobError> {
        let mut map = self
            .blobs
            .lock()
            .map_err(|_| BlobError::InvalidKey("poisoned".to_owned()))?;
        if let Some(existing) = map.get(key) {
            return if existing == bytes {
                Ok(())
            } else {
                Err(BlobError::AlreadyExists(key.to_owned()))
            };
        }
        map.insert(key.to_owned(), bytes.to_vec());
        Ok(())
    }

    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, BlobError> {
        let map = self
            .blobs
            .lock()
            .map_err(|_| BlobError::InvalidKey("poisoned".to_owned()))?;
        Ok(map.get(key).cloned())
    }

    fn delete(&self, key: &str) -> Result<(), BlobError> {
        let mut map = self
            .blobs
            .lock()
            .map_err(|_| BlobError::InvalidKey("poisoned".to_owned()))?;
        map.remove(key);
        Ok(())
    }

    fn exists(&self, key: &str) -> Result<bool, BlobError> {
        let map = self
            .blobs
            .lock()
            .map_err(|_| BlobError::InvalidKey("poisoned".to_owned()))?;
        Ok(map.contains_key(key))
    }
}

fn make_event(
    tool: Tool,
    session_id: &str,
    native_key: &str,
    ts_secs: i64,
    input: u64,
    output: u64,
    project: Option<&str>,
) -> Result<UsageEvent, Box<dyn std::error::Error>> {
    Ok(UsageEvent {
        event_id: compute_event_id(tool, session_id, native_key),
        tool,
        model: "claude-opus-5-5".to_owned(),
        session_id: session_id.to_owned(),
        is_subagent: false,
        subagent_id: None,
        timestamp: Timestamp::from_second(ts_secs)?,
        tokens: TokenCounts {
            input_tokens: input,
            output_tokens: output,
            ..TokenCounts::default()
        },
        project: project.map(str::to_owned),
        parent_session_id: None,
    })
}

// Covers: R-LFT-1
#[test]
fn unified_store_opens_wal_with_all_tables_persistent_local_machine_and_refuses_newer_schema()
-> TestResult {
    let dir = TempDir::new()?;
    let db = dir.path().join("tokonomi.sqlite");

    let first_id = {
        let store = TokonomiStore::open(&db)?;
        assert_eq!(store.journal_mode()?.to_ascii_lowercase(), "wal");
        assert!(store.busy_timeout_ms()? >= 5_000);
        assert_eq!(store.synchronous_mode()?, 1);
        assert!(store.foreign_keys_enabled()?);

        let tables: BTreeSet<String> = store.table_names()?.into_iter().collect();
        for required in [
            "machines",
            "join_tokens",
            "usage_events",
            "sessions",
            "trace_chunks",
            "trace_fts",
            "source_cursors",
            "trace_cursors",
        ] {
            assert!(
                tables.contains(required),
                "missing table `{required}` in {tables:?}"
            );
        }

        let local = store.local_machine_record()?;
        assert!(local.is_local);
        assert!(!local.has_secret);
        assert!(local.machine_id.starts_with("m_"));
        assert_eq!(local.machine_id, store.local_machine_id()?);
        local.machine_id
    };

    // Re-opening preserves the exact same persistent local machine ID.
    {
        let store = TokonomiStore::open(&db)?;
        assert_eq!(store.local_machine_id()?, first_id);
    }

    // Recording an unknown newer migration must fail open with NewerSchema.
    {
        let conn = rusqlite::Connection::open(&db)?;
        conn.execute(
            "INSERT INTO __diesel_schema_migrations (version) VALUES ('20991231000000')",
            [],
        )?;
    }
    let err = TokonomiStore::open(&db)
        .err()
        .ok_or("expected NewerSchema error")?;
    assert!(matches!(err, StoreError::NewerSchema(_)), "got {err:?}");
    Ok(())
}

// Covers: R-LFT-2
#[test]
fn unified_store_migrates_legacy_local_and_hub_schemas_preserving_all_rows() -> TestResult {
    let dir = TempDir::new()?;

    // 1) Legacy local tokonomi.sqlite (v1 + v2).
    let legacy_local = dir.path().join("legacy_local.sqlite");
    let old_event_id = compute_event_id(Tool::ClaudeCode, "s-old", "m1:r1");
    {
        let conn = rusqlite::Connection::open(&legacy_local)?;
        conn.execute_batch(LEGACY_LOCAL_V1_SQL)?;
        conn.execute_batch(LEGACY_LOCAL_V2_SQL)?;
        conn.execute_batch(
            "CREATE TABLE __diesel_schema_migrations (
                version VARCHAR(50) PRIMARY KEY NOT NULL,
                run_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
             );
             INSERT INTO __diesel_schema_migrations (version) VALUES ('20261209000000');
             INSERT INTO __diesel_schema_migrations (version) VALUES ('20261210000000');",
        )?;
        conn.execute(
            "INSERT INTO usage_events VALUES (?1, 'claude_code', 'claude-opus-5-5', 's-old',
             0, NULL, 1765000000000000, '2025-12-06', 100, 50, 0, 10, 0, 0, NULL, 'github.com/a/b', NULL)",
            [&old_event_id],
        )?;
        conn.execute(
            "INSERT INTO source_cursors VALUES ('/logs/s-old.jsonl', '1:2', 512, NULL, NULL)",
            [],
        )?;
        conn.execute(
            "INSERT INTO trace_cursors VALUES ('/logs/s-old.jsonl', '1:2', 512, NULL, NULL, 1, 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa')",
            [],
        )?;
    }

    let migrated_local = TokonomiStore::open(&legacy_local)?;
    let local_id = migrated_local.local_machine_id()?;
    let events = migrated_local.list_usage_events(Some(&local_id))?;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].0, local_id);
    assert_eq!(events[0].1.event_id, old_event_id);
    assert_eq!(events[0].1.tokens.input_tokens, 100);
    assert_eq!(events[0].1.tokens.output_tokens, 50);
    assert!(
        migrated_local
            .get_source_cursor("/logs/s-old.jsonl")?
            .is_some()
    );
    assert!(
        migrated_local
            .get_trace_cursor("/logs/s-old.jsonl")?
            .is_some()
    );

    // 2) Legacy hub.sqlite with remote machine, join token, usage event, session, and trace chunk.
    let legacy_hub = dir.path().join("legacy_hub.sqlite");
    let remote_event_id = compute_event_id(Tool::Codex, "s-rem", "k1");
    {
        let conn = rusqlite::Connection::open(&legacy_hub)?;
        conn.execute_batch(
            "CREATE TABLE __diesel_schema_migrations (
                version VARCHAR(50) PRIMARY KEY NOT NULL,
                run_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
             );
             CREATE TABLE machines (
                machine_id TEXT PRIMARY KEY NOT NULL,
                hostname TEXT NOT NULL,
                secret_hash BLOB NOT NULL,
                created_at_us BIGINT NOT NULL,
                revoked_at_us BIGINT,
                os TEXT,
                arch TEXT,
                agent_version TEXT,
                last_seen_at_us BIGINT
             );
             CREATE TABLE join_tokens (
                token_hash BLOB PRIMARY KEY NOT NULL,
                machine_id TEXT REFERENCES machines(machine_id),
                created_at_us BIGINT NOT NULL,
                expires_at_us BIGINT NOT NULL,
                consumed_at_us BIGINT
             );
             CREATE TABLE hub_usage_events (
                machine_id TEXT NOT NULL REFERENCES machines(machine_id),
                event_id TEXT NOT NULL,
                tool TEXT NOT NULL,
                model TEXT NOT NULL,
                session_id TEXT NOT NULL,
                is_subagent BOOLEAN NOT NULL,
                subagent_id TEXT,
                project TEXT,
                parent_session_id TEXT,
                timestamp_us BIGINT NOT NULL,
                day_utc TEXT NOT NULL,
                input_tokens BIGINT NOT NULL,
                output_tokens BIGINT NOT NULL,
                thinking_tokens BIGINT NOT NULL,
                cache_read_tokens BIGINT NOT NULL,
                cache_write_5m_tokens BIGINT NOT NULL,
                cache_write_1h_tokens BIGINT NOT NULL,
                PRIMARY KEY (machine_id, event_id)
             );
             CREATE TABLE sessions (
                machine_id TEXT NOT NULL REFERENCES machines(machine_id),
                tool TEXT NOT NULL,
                session_id TEXT NOT NULL,
                project TEXT,
                parent_session_id TEXT,
                is_subagent BOOLEAN NOT NULL,
                first_event_us BIGINT NOT NULL,
                last_event_us BIGINT NOT NULL,
                event_count BIGINT NOT NULL,
                input_tokens BIGINT NOT NULL,
                output_tokens BIGINT NOT NULL,
                thinking_tokens BIGINT NOT NULL,
                cache_read_tokens BIGINT NOT NULL,
                cache_write_5m_tokens BIGINT NOT NULL,
                cache_write_1h_tokens BIGINT NOT NULL,
                PRIMARY KEY (machine_id, tool, session_id)
             );
             CREATE TABLE trace_chunks (
                machine_id TEXT NOT NULL REFERENCES machines(machine_id),
                tool TEXT NOT NULL,
                session_id TEXT NOT NULL,
                source_hash TEXT NOT NULL,
                seq BIGINT NOT NULL,
                sha256 TEXT NOT NULL,
                blob_key TEXT NOT NULL,
                compressed_bytes BIGINT NOT NULL,
                parser_version BIGINT NOT NULL,
                indexed_at_us BIGINT,
                PRIMARY KEY (machine_id, tool, source_hash, seq)
             );
             INSERT INTO machines VALUES ('m_remote1', 'work-box', X'AABB', 100, NULL, 'linux', 'x86_64', '0.1.0', 200);
             INSERT INTO sessions VALUES ('m_remote1', 'codex', 's-rem', 'github.com/org/app', NULL, 0, 1765000000000000, 1765000000000000, 1, 77, 33, 0, 0, 0, 0);
             INSERT INTO trace_chunks VALUES ('m_remote1', 'codex', 's-rem', 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb', 0, 'cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc', 'traces/m_remote1/codex/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb/00000000.zst', 42, 1, NULL);",
        )?;
        conn.execute(
            "INSERT INTO hub_usage_events VALUES ('m_remote1', ?1, 'codex', 'gpt-5', 's-rem', 0, NULL, 'github.com/org/app', NULL, 1765000000000000, '2025-12-06', 77, 33, 0, 0, 0, 0)",
            [&remote_event_id],
        )?;
    }

    let migrated_hub = TokonomiStore::open(&legacy_hub)?;
    assert_ne!(migrated_hub.local_machine_id()?, "m_remote1");
    let remote_events = migrated_hub.list_usage_events(Some("m_remote1"))?;
    assert_eq!(remote_events.len(), 1);
    assert_eq!(remote_events[0].1.event_id, remote_event_id);
    assert_eq!(remote_events[0].1.tokens.input_tokens, 77);
    assert_eq!(migrated_hub.list_sessions(Some("m_remote1"))?.len(), 1);
    assert_eq!(migrated_hub.list_trace_chunks(Some("m_remote1"))?.len(), 1);
    Ok(())
}

proptest! {
    // Covers: R-LFT-2
    #[test]
    fn migrating_legacy_local_events_preserves_every_event_id_and_token_count(
        inputs in proptest::collection::vec(1u64..10_000, 1..6),
    ) {
        let dir = TempDir::new().map_err(|e| TestCaseError::fail(e.to_string()))?;
        let db = dir.path().join("legacy.sqlite");
        let mut expected = Vec::new();
        {
            let conn = rusqlite::Connection::open(&db)
                .map_err(|e| TestCaseError::fail(e.to_string()))?;
            conn.execute_batch(LEGACY_LOCAL_V1_SQL)
                .map_err(|e| TestCaseError::fail(e.to_string()))?;
            conn.execute_batch(LEGACY_LOCAL_V2_SQL)
                .map_err(|e| TestCaseError::fail(e.to_string()))?;
            conn.execute_batch(
                "CREATE TABLE __diesel_schema_migrations (
                    version VARCHAR(50) PRIMARY KEY NOT NULL,
                    run_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
                 );
                 INSERT INTO __diesel_schema_migrations (version) VALUES ('20261209000000');
                 INSERT INTO __diesel_schema_migrations (version) VALUES ('20261210000000');",
            ).map_err(|e| TestCaseError::fail(e.to_string()))?;
            for (idx, tok) in inputs.iter().enumerate() {
                let eid = compute_event_id(Tool::ClaudeCode, "s-prop", &format!("k-{idx}"));
                conn.execute(
                    "INSERT INTO usage_events VALUES (?1, 'claude_code', 'claude-opus-5-5', 's-prop',
                     0, NULL, ?2, '2025-12-06', ?3, 1, 0, 0, 0, 0, NULL, NULL, NULL)",
                    rusqlite::params![&eid, 1_765_000_000_000_000i64 + i64::try_from(idx).unwrap_or(0), i64::try_from(*tok).unwrap_or(0)],
                ).map_err(|e| TestCaseError::fail(e.to_string()))?;
                expected.push((eid, *tok));
            }
        }
        let store = TokonomiStore::open(&db).map_err(|e| TestCaseError::fail(e.to_string()))?;
        let local_id = store.local_machine_id().map_err(|e| TestCaseError::fail(e.to_string()))?;
        let actual = store.list_usage_events(Some(&local_id)).map_err(|e| TestCaseError::fail(e.to_string()))?;
        prop_assert_eq!(actual.len(), expected.len());
        for (eid, tok) in expected {
            let found = actual.iter().find(|(_, e)| e.event_id == eid);
            prop_assert!(found.is_some());
            if let Some((_, e)) = found {
                prop_assert_eq!(e.tokens.input_tokens, tok);
            }
        }
    }
}

// Covers: R-LFT-5
#[test]
fn commit_local_scan_batch_updates_events_sessions_and_cursor_atomically() -> TestResult {
    let mut store = TokonomiStore::open_in_memory()?;
    let local_id = store.local_machine_id()?;
    let cursor = SourceCursor {
        source_path: "/logs/s1.jsonl".to_owned(),
        file_id: Some("10:20".to_owned()),
        byte_offset: 1024,
        last_row_idx: None,
        checkpoint_json: None,
    };
    let e1 = make_event(
        Tool::ClaudeCode,
        "s1",
        "k1",
        1_765_000_100,
        100,
        20,
        Some("github.com/acme/tokonomi"),
    )?;
    let e2 = make_event(
        Tool::ClaudeCode,
        "s1",
        "k2",
        1_765_000_200,
        250,
        50,
        Some("github.com/acme/tokonomi"),
    )?;

    store.commit_local_scan_batch(&cursor, &[e1, e2])?;

    let sessions = store.list_sessions(Some(&local_id))?;
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].machine_id, local_id);
    assert_eq!(sessions[0].session_id, "s1");
    assert_eq!(
        sessions[0].project.as_deref(),
        Some("github.com/acme/tokonomi")
    );
    assert_eq!(sessions[0].event_count, 2);
    assert_eq!(sessions[0].tokens.input_tokens, 350);
    assert_eq!(sessions[0].tokens.output_tokens, 70);
    assert_eq!(sessions[0].first_event_us, 1_765_000_100_000_000);
    assert_eq!(sessions[0].last_event_us, 1_765_000_200_000_000);
    assert_eq!(store.get_source_cursor("/logs/s1.jsonl")?, Some(cursor));
    Ok(())
}

proptest! {
    // Covers: R-LFT-5
    #[test]
    fn commit_local_scan_batch_session_rollup_matches_event_sum(
        inputs in proptest::collection::vec(1u64..5_000, 1..8),
    ) {
        let mut store = TokonomiStore::open_in_memory()
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        let local_id = store.local_machine_id().map_err(|e| TestCaseError::fail(e.to_string()))?;
        let mut events = Vec::new();
        for (i, tok) in inputs.iter().enumerate() {
            events.push(UsageEvent {
                event_id: compute_event_id(Tool::Codex, "sess-p", &format!("ev-{i}")),
                tool: Tool::Codex,
                model: "gpt-5".to_owned(),
                session_id: "sess-p".to_owned(),
                is_subagent: false,
                subagent_id: None,
                timestamp: Timestamp::from_second(1_765_000_000 + i64::try_from(i).unwrap_or(0))
                    .map_err(|e| TestCaseError::fail(e.to_string()))?,
                tokens: TokenCounts {
                    input_tokens: *tok,
                    ..TokenCounts::default()
                },
                project: Some("github.com/acme/p".to_owned()),
                parent_session_id: None,
            });
        }
        let cursor = SourceCursor {
            source_path: "/logs/codex.jsonl".to_owned(),
            file_id: Some("1:1".to_owned()),
            byte_offset: 512,
            last_row_idx: None,
            checkpoint_json: None,
        };
        store.commit_local_scan_batch(&cursor, &events)
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        let sessions = store.list_sessions(Some(&local_id))
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        prop_assert_eq!(sessions.len(), 1);
        let expected_sum: u64 = inputs.iter().sum();
        prop_assert_eq!(sessions[0].tokens.input_tokens, expected_sum);
        prop_assert_eq!(sessions[0].event_count, u64::try_from(inputs.len()).unwrap_or(0));
    }
}

// Covers: R-LFT-19
#[test]
fn purge_expired_local_traces_removes_old_local_chunks_only_preserving_usage_sessions_cursors_and_remotes()
-> TestResult {
    let mut store = TokonomiStore::open_in_memory()?;
    let blobs = MemBlobStore::default();
    let local_id = store.local_machine_id()?;
    store.create_remote_machine("m_remote", "other-mac", b"hash", 1_000)?;

    // Seed usage + session for local machine.
    let ev = make_event(
        Tool::ClaudeCode,
        "s-old",
        "k1",
        1_700_000_000,
        100,
        10,
        Some("github.com/acme/app"),
    )?;
    store.commit_local_scan_batch(
        &SourceCursor {
            source_path: "/logs/s-old.jsonl".to_owned(),
            file_id: Some("1:1".to_owned()),
            byte_offset: 100,
            last_row_idx: None,
            checkpoint_json: None,
        },
        &[ev],
    )?;

    let hash_old = compute_source_hash(Tool::ClaudeCode, "/logs/s-old.jsonl", Some("1:1"), 100);
    let hash_new = compute_source_hash(Tool::ClaudeCode, "/logs/s-new.jsonl", Some("1:2"), 200);
    let old_key = blob_key(&local_id, Tool::ClaudeCode, &hash_old, 0);
    let new_key = blob_key(&local_id, Tool::ClaudeCode, &hash_new, 0);
    let remote_key = blob_key("m_remote", Tool::ClaudeCode, &hash_old, 0);

    blobs.put(&old_key, b"old-zst")?;
    blobs.put(&new_key, b"new-zst")?;
    blobs.put(&remote_key, b"remote-zst")?;

    let old_cursor = TraceCursor {
        source_path: "/logs/s-old.jsonl".to_owned(),
        file_id: Some("1:1".to_owned()),
        byte_offset: 500,
        last_row_idx: None,
        last_meta_idx: None,
        next_seq: 1,
        source_hash: hash_old.clone(),
    };
    store.commit_local_trace_batch(
        &old_cursor,
        &[NewLocalTraceChunk {
            tool: Tool::ClaudeCode,
            session_id: "s-old".to_owned(),
            source_hash: hash_old.clone(),
            seq: 0,
            sha256: sha256_hex(b"old-zst"),
            blob_key: old_key.clone(),
            compressed_bytes: 7,
            parser_version: 1,
            captured_at_us: 1_000, // older than cutoff, still unsynced (synced_at = NULL)
            project: Some("github.com/acme/app".to_owned()),
        }],
    )?;
    store.commit_local_trace_batch(
        &TraceCursor {
            source_path: "/logs/s-new.jsonl".to_owned(),
            file_id: Some("1:2".to_owned()),
            byte_offset: 500,
            last_row_idx: None,
            last_meta_idx: None,
            next_seq: 1,
            source_hash: hash_new.clone(),
        },
        &[NewLocalTraceChunk {
            tool: Tool::ClaudeCode,
            session_id: "s-new".to_owned(),
            source_hash: hash_new,
            seq: 0,
            sha256: sha256_hex(b"new-zst"),
            blob_key: new_key.clone(),
            compressed_bytes: 7,
            parser_version: 1,
            captured_at_us: 10_000, // newer than cutoff
            project: Some("github.com/acme/app".to_owned()),
        }],
    )?;
    store.put_remote_trace_chunk(
        "m_remote",
        &NewLocalTraceChunk {
            tool: Tool::ClaudeCode,
            session_id: "s-old".to_owned(),
            source_hash: hash_old,
            seq: 0,
            sha256: sha256_hex(b"remote-zst"),
            blob_key: remote_key.clone(),
            compressed_bytes: 10,
            parser_version: 1,
            captured_at_us: 1_000, // old, but belongs to remote machine
            project: None,
        },
    )?;

    let report = store.purge_expired_local_traces(&blobs, 5_000)?;
    assert_eq!(report.chunks_deleted, 1);
    assert!(!blobs.exists(&old_key)?);
    assert!(blobs.exists(&new_key)?);
    assert!(blobs.exists(&remote_key)?);
    assert_eq!(store.list_trace_chunks(Some(&local_id))?.len(), 1);
    assert_eq!(store.list_trace_chunks(Some("m_remote"))?.len(), 1);
    // Usage events, sessions, and trace_cursors remain intact.
    assert_eq!(store.list_usage_events(Some(&local_id))?.len(), 1);
    assert_eq!(store.list_sessions(Some(&local_id))?.len(), 1);
    assert_eq!(
        store.get_trace_cursor("/logs/s-old.jsonl")?,
        Some(old_cursor)
    );
    Ok(())
}

// Covers: R-LFT-20
#[test]
fn reset_local_sync_state_resets_only_local_usage_events_and_trace_chunks() -> TestResult {
    let mut store = TokonomiStore::open_in_memory()?;
    let local_id = store.local_machine_id()?;
    store.create_remote_machine("m_remote", "other-mac", b"hash", 1_000)?;

    let local_ev = make_event(Tool::ClaudeCode, "s1", "k1", 1_765_000_000, 100, 20, None)?;
    let remote_ev = make_event(Tool::ClaudeCode, "s2", "k2", 1_765_000_000, 200, 40, None)?;
    let src_cursor = SourceCursor {
        source_path: "/logs/s1.jsonl".to_owned(),
        file_id: Some("1:1".to_owned()),
        byte_offset: 128,
        last_row_idx: None,
        checkpoint_json: None,
    };
    store.commit_local_scan_batch(&src_cursor, std::slice::from_ref(&local_ev))?;
    store.mark_local_events_synced(
        std::slice::from_ref(&local_ev.event_id),
        Timestamp::from_second(10)?,
    )?;
    store.ingest_remote_events("m_remote", &[remote_ev])?;

    let hash = compute_source_hash(Tool::ClaudeCode, "/logs/s1.jsonl", Some("1:1"), 100);
    let tr_cursor = TraceCursor {
        source_path: "/logs/s1.jsonl".to_owned(),
        file_id: Some("1:1".to_owned()),
        byte_offset: 128,
        last_row_idx: None,
        last_meta_idx: None,
        next_seq: 1,
        source_hash: hash.clone(),
    };
    store.commit_local_trace_batch(
        &tr_cursor,
        &[NewLocalTraceChunk {
            tool: Tool::ClaudeCode,
            session_id: "s1".to_owned(),
            source_hash: hash.clone(),
            seq: 0,
            sha256: sha256_hex(b"zst"),
            blob_key: blob_key(&local_id, Tool::ClaudeCode, &hash, 0),
            compressed_bytes: 3,
            parser_version: 1,
            captured_at_us: 1_000,
            project: None,
        }],
    )?;
    store.mark_local_chunk_synced(Tool::ClaudeCode, &hash, 0, 2_000)?;
    store.put_remote_trace_chunk(
        "m_remote",
        &NewLocalTraceChunk {
            tool: Tool::ClaudeCode,
            session_id: "s2".to_owned(),
            source_hash: hash.clone(),
            seq: 0,
            sha256: sha256_hex(b"zst"),
            blob_key: blob_key("m_remote", Tool::ClaudeCode, &hash, 0),
            compressed_bytes: 3,
            parser_version: 1,
            captured_at_us: 1_000,
            project: None,
        },
    )?;

    assert!(store.list_local_unsynced_events(10)?.is_empty());
    assert!(store.list_local_unsynced_chunks(10)?.is_empty());

    let report = store.reset_local_sync_state()?;
    assert_eq!(report.events_reset, 1);
    assert_eq!(report.chunks_reset, 1);
    assert_eq!(store.list_local_unsynced_events(10)?.len(), 1);
    assert_eq!(store.list_local_unsynced_chunks(10)?.len(), 1);
    assert_eq!(store.list_usage_events(Some("m_remote"))?.len(), 1);
    assert_eq!(store.list_trace_chunks(Some("m_remote"))?.len(), 1);
    assert_eq!(store.get_source_cursor("/logs/s1.jsonl")?, Some(src_cursor));
    assert_eq!(store.get_trace_cursor("/logs/s1.jsonl")?, Some(tr_cursor));
    Ok(())
}
