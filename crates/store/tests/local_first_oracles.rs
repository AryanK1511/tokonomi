use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use jiff::Timestamp;
use proptest::prelude::*;
use tempfile::TempDir;
use tokonomi_core::blob::{BlobError, ChunkBlobStore};
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent, compute_event_id, sha256_hex};
use tokonomi_core::trace::{blob_key, compute_source_hash};
use tokonomi_store::StoreError;
use tokonomi_store::{NewLocalTraceChunk, QueryFilter, TokonomiStore};
use tokonomi_store::{SourceCursor, TraceCursor};

type TestResult = Result<(), Box<dyn std::error::Error>>;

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
        provider: None,
        billing_observed_us: None,
        billing_method: None,
        plan: None,
        actual_spend_nanodollars: None,
        response_hash: None,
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

    // A database from before the unified schema is refused and left untouched.
    let old = dir.path().join("old.sqlite");
    {
        let conn = rusqlite::Connection::open(&old)?;
        conn.execute_batch(
            "CREATE TABLE __diesel_schema_migrations (
                version VARCHAR(50) PRIMARY KEY NOT NULL,
                run_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
             );
             INSERT INTO __diesel_schema_migrations (version) VALUES ('20261209000000');
             CREATE TABLE usage_events (event_id TEXT PRIMARY KEY);
             INSERT INTO usage_events VALUES ('kept');",
        )?;
    }
    let err = TokonomiStore::open(&old)
        .err()
        .ok_or("expected UnsupportedSchema error")?;
    assert!(
        matches!(err, StoreError::UnsupportedSchema(_)),
        "got {err:?}"
    );
    let conn = rusqlite::Connection::open(&old)?;
    let kept: String = conn.query_row("SELECT event_id FROM usage_events", [], |r| r.get(0))?;
    assert_eq!(kept, "kept");
    assert!(
        conn.prepare("SELECT 1 FROM machines").is_err(),
        "refused open must not create unified tables"
    );
    Ok(())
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
                provider: None,
                billing_observed_us: None,
                billing_method: None,
                plan: None,
                actual_spend_nanodollars: None,
                response_hash: None,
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

// Covers: R-LFT-20 R-DB-2 R-STOR-8
#[test]
fn reset_local_sync_state_resets_only_local_usage_events_and_trace_chunks() -> TestResult {
    let tmp = TempDir::new()?;
    let path = tmp.path().join("tokonomi.sqlite");
    let mut store = TokonomiStore::open(&path)?;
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

    drop(store);
    let mut store = TokonomiStore::open(&path)?;
    assert_eq!(store.local_machine_id()?, local_id);
    let chunks = store.list_trace_chunks(Some(&local_id))?;
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0].synced_at_us, Some(2_000));
    assert_eq!(chunks[0].source_hash, tr_cursor.source_hash);
    assert_eq!(
        chunks[0].blob_key,
        blob_key(&local_id, Tool::ClaudeCode, &hash, 0)
    );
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

// Covers: R-HIST-2 R-LFT-1 INV-5
#[test]
fn history_and_checkpoint_survive_reopen_without_an_installed_parser() -> TestResult {
    let tmp = TempDir::new()?;
    let path = tmp.path().join("tokonomi.sqlite");
    let tool = "retired".parse()?;
    let event = make_event(tool, "s", "k", 1_765_000_000, 20, 1, None)?;
    let cursor = SourceCursor {
        source_path: "old.jsonl".into(),
        file_id: None,
        byte_offset: 37,
        last_row_idx: None,
        checkpoint_json: Some(r#"{"session_id":"s"}"#.into()),
    };
    let mut store = TokonomiStore::open(&path)?;
    let local_id = store.local_machine_id()?;
    for _ in 0..2 {
        store.commit_local_scan_batch(&cursor, std::slice::from_ref(&event))?;
    }
    drop(store);
    for _ in 0..2 {
        let store = TokonomiStore::open(&path)?;
        assert_eq!(store.local_machine_id()?, local_id);
        assert_eq!(
            store.get_source_cursor("old.jsonl")?.as_ref(),
            Some(&cursor)
        );
        let all = store.query_local_events(&QueryFilter::default())?;
        assert_eq!(all.as_slice(), std::slice::from_ref(&event));
        assert_eq!(
            all,
            store.query_local_events(&QueryFilter {
                tool: Some(tool),
                ..QueryFilter::default()
            })?
        );
        let sessions = store.list_sessions(None)?;
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].tool, tool);
        assert_eq!(sessions[0].tokens, event.tokens);
    }
    Ok(())
}

// Covers: R-STOR-39
#[test]
fn trace_metadata_has_no_redaction_policy_or_pattern_fingerprints() -> TestResult {
    let dir = TempDir::new()?;
    let db = dir.path().join("tokonomi.sqlite");
    drop(TokonomiStore::open(&db)?);
    let conn = rusqlite::Connection::open(db)?;
    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info('trace_chunks')")?;
    let columns = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    assert!(columns.iter().any(|name| name == "sha256"));
    assert!(
        columns
            .iter()
            .all(|name| !name.contains("redact") && !name.contains("pattern")),
        "{columns:?}"
    );
    Ok(())
}
