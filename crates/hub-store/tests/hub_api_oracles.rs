use std::collections::BTreeMap;
use std::error::Error;
use std::path::Path;
use std::sync::Mutex;

use jiff::Timestamp;
use proptest::prelude::*;
use tempfile::TempDir;
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent, compute_event_id, sha256_hex};
use tokonomi_core::trace::{blob_key, compute_source_hash, encode_chunk};
use tokonomi_hub_store::{
    BlobError, ChunkBlobStore, ChunkUpload, HubStore, NewMachine, PutChunkOutcome, SearchFilter,
    SessionListFilter, SubagentFilter, TraceDeletion, TranscriptTurnKind, UsageQueryFilter,
};

type TestResult = Result<(), Box<dyn Error>>;

const M_A: &str = "m_AAAAAAAAAAAAAAAAAAAAAA";
const M_B: &str = "m_BBBBBBBBBBBBBBBBBBBBBB";

#[derive(Debug, Default)]
struct MemBlobs {
    objects: Mutex<BTreeMap<String, Vec<u8>>>,
}

impl MemBlobs {
    fn map(&self) -> Result<std::sync::MutexGuard<'_, BTreeMap<String, Vec<u8>>>, BlobError> {
        self.objects
            .lock()
            .map_err(|_| BlobError::Io(std::io::Error::other("poisoned")))
    }

    fn overwrite(&self, key: &str, bytes: Vec<u8>) -> Result<(), BlobError> {
        self.map()?.insert(key.to_owned(), bytes);
        Ok(())
    }

    fn remove_raw(&self, key: &str) -> Result<(), BlobError> {
        self.map()?.remove(key);
        Ok(())
    }
}

impl ChunkBlobStore for MemBlobs {
    fn put(&self, key: &str, bytes: &[u8]) -> Result<(), BlobError> {
        let mut map = self.map()?;
        match map.get(key) {
            Some(existing) if existing == bytes => Ok(()),
            Some(_) => Err(BlobError::AlreadyExists(key.to_owned())),
            None => {
                map.insert(key.to_owned(), bytes.to_vec());
                Ok(())
            }
        }
    }

    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, BlobError> {
        Ok(self.map()?.get(key).cloned())
    }

    fn delete(&self, key: &str) -> Result<(), BlobError> {
        self.map()?.remove(key);
        Ok(())
    }

    fn exists(&self, key: &str) -> Result<bool, BlobError> {
        Ok(self.map()?.contains_key(key))
    }
}

fn open_with_machines(dir: &Path) -> Result<HubStore, Box<dyn Error>> {
    let store = HubStore::open(&dir.join("hub.sqlite"))?;
    store.create_machine(&NewMachine {
        machine_id: M_A.to_owned(),
        hostname: "alpha.local".to_owned(),
        secret_hash: vec![1u8; 32],
        created_at_us: 1_000,
    })?;
    store.create_machine(&NewMachine {
        machine_id: M_B.to_owned(),
        hostname: "beta.local".to_owned(),
        secret_hash: vec![2u8; 32],
        created_at_us: 2_000,
    })?;
    Ok(store)
}

#[expect(
    clippy::too_many_arguments,
    reason = "concise test builder for usage events"
)]
fn make_event(
    tool: Tool,
    session_id: &str,
    native_key: &str,
    model: &str,
    ts_us: i64,
    input_tokens: u64,
    project: Option<&str>,
    parent_session_id: Option<&str>,
    is_subagent: bool,
) -> Result<UsageEvent, Box<dyn Error>> {
    Ok(UsageEvent {
        event_id: compute_event_id(tool, session_id, native_key),
        tool,
        model: model.to_owned(),
        session_id: session_id.to_owned(),
        is_subagent,
        subagent_id: is_subagent.then(|| format!("sub-{session_id}")),
        timestamp: Timestamp::from_microsecond(ts_us)?,
        tokens: TokenCounts {
            input_tokens,
            output_tokens: 50,
            thinking_tokens: 10,
            cache_read_tokens: 20,
            cache_write_5m_tokens: 5,
            cache_write_1h_tokens: 0,
        },
        project: project.map(str::to_owned),
        parent_session_id: parent_session_id.map(str::to_owned),
    })
}

#[expect(
    clippy::too_many_arguments,
    reason = "concise test helper for uploading trace chunks"
)]
fn upload_chunk(
    store: &HubStore,
    blobs: &MemBlobs,
    machine_id: &str,
    tool: Tool,
    session_id: &str,
    source_name: &str,
    seq: u64,
    raw: &[u8],
) -> Result<String, Box<dyn Error>> {
    let encoded = encode_chunk(raw)?;
    let source_hash = compute_source_hash(tool, source_name, None, 1);
    let outcome = store.put_trace_chunk(
        blobs,
        &ChunkUpload {
            machine_id: machine_id.to_owned(),
            tool,
            session_id: session_id.to_owned(),
            source_hash: source_hash.clone(),
            seq,
            sha256: encoded.sha256,
            parser_version: 1,
            compressed: encoded.compressed,
        },
    )?;
    assert_eq!(outcome, PutChunkOutcome::Stored);
    Ok(blob_key(machine_id, tool, &source_hash, seq))
}

// Covers: R-API-1
#[test]
fn telemetry_migration_upgrades_earlier_schema_and_preserves_existing_machines() -> TestResult {
    let dir = TempDir::new()?;
    let db_path = dir.path().join("hub.sqlite");

    {
        let conn = rusqlite::Connection::open(&db_path)?;
        conn.execute_batch(
            "CREATE TABLE __diesel_schema_migrations (
                version VARCHAR(50) PRIMARY KEY NOT NULL,
                run_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
            );
            INSERT INTO __diesel_schema_migrations (version) VALUES ('20261209000000');
            INSERT INTO __diesel_schema_migrations (version) VALUES ('20261210000000');",
        )?;
        conn.execute_batch(include_str!(
            "../migrations/2026-12-09-000000_create_hub_auth/up.sql"
        ))?;
        conn.execute_batch(include_str!(
            "../migrations/2026-12-10-000000_create_hub_storage/up.sql"
        ))?;
        conn.execute(
            "INSERT INTO machines (machine_id, hostname, secret_hash, created_at_us, revoked_at_us)
             VALUES (?1, ?2, ?3, ?4, NULL)",
            rusqlite::params![M_A, "legacy-host", vec![7u8; 32], 123_456i64],
        )?;
    }

    let store = HubStore::open(&db_path)?;
    let records = store.list_machine_records()?;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].machine_id, M_A);
    assert_eq!(records[0].hostname, "legacy-host");
    assert_eq!(records[0].created_at_us, 123_456);
    assert_eq!(records[0].os, None);
    assert_eq!(records[0].arch, None);
    assert_eq!(records[0].agent_version, None);
    assert_eq!(records[0].last_seen_at_us, None);
    assert_eq!(records[0].revoked_at_us, None);
    Ok(())
}

// Covers: R-API-2, R-API-3
#[test]
fn record_machine_seen_updates_telemetry_without_clearing_and_lists_ordered_records() -> TestResult
{
    let dir = TempDir::new()?;
    let store = HubStore::open(&dir.path().join("hub.sqlite"))?;
    store.create_machine(&NewMachine {
        machine_id: M_B.to_owned(),
        hostname: "second".to_owned(),
        secret_hash: vec![2u8; 32],
        created_at_us: 200,
    })?;
    store.create_machine(&NewMachine {
        machine_id: M_A.to_owned(),
        hostname: "first".to_owned(),
        secret_hash: vec![1u8; 32],
        created_at_us: 100,
    })?;

    store.record_machine_seen(M_A, 5_000, Some("macOS 15.4"), Some("arm64"), Some("0.5.0"))?;
    store.record_machine_seen(M_A, 9_000, None, Some(""), Some("0.5.1"))?;

    let records = store.list_machine_records()?;
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].machine_id, M_A);
    assert_eq!(records[0].hostname, "first");
    assert_eq!(records[0].os.as_deref(), Some("macOS 15.4"));
    assert_eq!(records[0].arch.as_deref(), Some("arm64"));
    assert_eq!(records[0].agent_version.as_deref(), Some("0.5.1"));
    assert_eq!(records[0].last_seen_at_us, Some(9_000));
    assert_eq!(records[1].machine_id, M_B);
    assert_eq!(records[1].last_seen_at_us, None);
    Ok(())
}

// Covers: R-API-4
#[test]
fn query_usage_events_applies_filters_and_deterministic_ordering() -> TestResult {
    let dir = TempDir::new()?;
    let store = open_with_machines(dir.path())?;

    let e1 = make_event(
        Tool::ClaudeCode,
        "s1",
        "k1",
        "claude-sonnet-4-5",
        10_000,
        100,
        Some("/w/a"),
        None,
        false,
    )?;
    let e2 = make_event(
        Tool::Codex,
        "s2",
        "k2",
        "gpt-5",
        20_000,
        200,
        Some("/w/b"),
        Some("s1"),
        true,
    )?;
    let e3 = make_event(
        Tool::ClaudeCode,
        "s3",
        "k3",
        "claude-sonnet-4-5",
        20_000,
        300,
        Some("/w/a"),
        None,
        false,
    )?;
    store.ingest_events(M_A, &[e1.clone(), e2.clone()])?;
    store.ingest_events(M_B, std::slice::from_ref(&e3))?;

    let all = store.query_usage_events(&UsageQueryFilter::default())?;
    assert_eq!(all.len(), 3);
    assert_eq!(all[0].machine_id, M_A);
    assert_eq!(all[0].event.event_id, e1.event_id);
    assert_eq!(all[1].machine_id, M_A);
    assert_eq!(all[1].event.event_id, e2.event_id);
    assert_eq!(all[2].machine_id, M_B);
    assert_eq!(all[2].event.event_id, e3.event_id);

    let filtered = store.query_usage_events(&UsageQueryFilter {
        since_us: Some(15_000),
        until_us: Some(25_000),
        tool: Some(Tool::ClaudeCode),
        machine_id: Some(M_B.to_owned()),
        subagents: SubagentFilter::Exclude,
    })?;
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].event.event_id, e3.event_id);

    let sub_only = store.query_usage_events(&UsageQueryFilter {
        subagents: SubagentFilter::Only,
        ..UsageQueryFilter::default()
    })?;
    assert_eq!(sub_only.len(), 1);
    assert_eq!(sub_only[0].event.event_id, e2.event_id);
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(16))]
    // Covers: R-API-4
    #[test]
    fn query_usage_events_always_returns_sorted_filtered_subset(
        timestamps in proptest::collection::vec(1_000_000i64..9_000_000i64, 1..12),
        cutoff in 1_000_000i64..9_000_000i64,
    ) {
        let dir = TempDir::new().map_err(|e| TestCaseError::fail(e.to_string()))?;
        let store = open_with_machines(dir.path()).map_err(|e| TestCaseError::fail(e.to_string()))?;
        for (i, ts) in timestamps.iter().enumerate() {
            let tool = if i % 2 == 0 { Tool::ClaudeCode } else { Tool::Codex };
            let machine = if i % 3 == 0 { M_A } else { M_B };
            let ev = make_event(
                tool,
                &format!("s-{i}"),
                &format!("k-{i}"),
                "gpt-5",
                *ts,
                10,
                None,
                None,
                i % 4 == 0,
            )
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
            store.ingest_events(machine, &[ev]).map_err(|e| TestCaseError::fail(e.to_string()))?;
        }
        let rows = store
            .query_usage_events(&UsageQueryFilter {
                since_us: Some(cutoff),
                ..UsageQueryFilter::default()
            })
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        for row in &rows {
            prop_assert!(row.event.timestamp.as_microsecond() >= cutoff);
        }
        for pair in rows.windows(2) {
            let a = (
                pair[0].event.timestamp.as_microsecond(),
                pair[0].machine_id.as_str(),
                pair[0].event.event_id.as_str(),
            );
            let b = (
                pair[1].event.timestamp.as_microsecond(),
                pair[1].machine_id.as_str(),
                pair[1].event.event_id.as_str(),
            );
            prop_assert!(a <= b);
        }
    }
}

// Covers: R-API-5, R-API-6
#[test]
fn sessions_filtered_and_session_detail_return_tree_descendants_and_steps() -> TestResult {
    let dir = TempDir::new()?;
    let blobs = MemBlobs::default();
    let store = open_with_machines(dir.path())?;

    let root_ev1 = make_event(
        Tool::ClaudeCode,
        "sess-root",
        "k1",
        "claude-sonnet-4-5",
        10_000,
        100,
        Some("/Users/dev/Tokonomi"),
        None,
        false,
    )?;
    let child_ev = make_event(
        Tool::ClaudeCode,
        "sess-child",
        "k2",
        "claude-sonnet-4-5",
        15_000,
        200,
        Some("/Users/dev/Tokonomi"),
        Some("sess-root"),
        true,
    )?;
    let grandchild_ev = make_event(
        Tool::ClaudeCode,
        "sess-grandchild",
        "k3",
        "claude-sonnet-4-5",
        20_000,
        300,
        Some("/Users/dev/Tokonomi"),
        Some("sess-child"),
        true,
    )?;
    let other_ev = make_event(
        Tool::Codex,
        "sess-other",
        "k4",
        "gpt-5",
        30_000,
        400,
        Some("/srv/other"),
        None,
        false,
    )?;
    store.ingest_events(
        M_A,
        &[root_ev1.clone(), child_ev.clone(), grandchild_ev.clone()],
    )?;
    store.ingest_events(M_B, &[other_ev])?;

    upload_chunk(
        &store,
        &blobs,
        M_A,
        Tool::ClaudeCode,
        "sess-root",
        "root.jsonl",
        0,
        b"{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hello\"}}\n",
    )?;

    let by_q = store.list_sessions_filtered(&SessionListFilter {
        q: Some("tokonomi".to_owned()),
        ..SessionListFilter::default()
    })?;
    assert_eq!(by_q.len(), 3);
    assert_eq!(by_q[0].session_id, "sess-grandchild");

    let by_tool_machine = store.list_sessions_filtered(&SessionListFilter {
        tool: Some(Tool::Codex),
        machine_id: Some(M_B.to_owned()),
        q: Some("other".to_owned()),
    })?;
    assert_eq!(by_tool_machine.len(), 1);
    assert_eq!(by_tool_machine[0].session_id, "sess-other");

    let detail = store
        .get_session_detail(M_A, "sess-root", None)?
        .ok_or("expected session detail")?;
    assert_eq!(detail.session.session_id, "sess-root");
    assert!(detail.has_traces);
    assert_eq!(detail.descendants.len(), 2);
    assert_eq!(detail.steps.len(), 3);
    assert_eq!(detail.steps[0].event_id, root_ev1.event_id);
    assert_eq!(detail.steps[1].event_id, child_ev.event_id);
    assert_eq!(detail.steps[2].event_id, grandchild_ev.event_id);

    assert!(
        store
            .get_session_detail(M_A, "nonexistent", None)?
            .is_none()
    );
    Ok(())
}

// Covers: R-API-7
#[test]
fn read_session_transcript_orders_turns_and_skips_corrupt_or_missing_blobs() -> TestResult {
    let dir = TempDir::new()?;
    let blobs = MemBlobs::default();
    let store = open_with_machines(dir.path())?;

    assert!(
        store
            .read_session_transcript(&blobs, M_A, "missing-session", None)?
            .is_none()
    );

    let chunk0 = concat!(
        "{\"type\":\"user\",\"timestamp\":\"2026-12-10T10:00:00Z\",\"message\":{\"role\":\"user\",\"content\":\"Build the API\"}}\n",
        "not-valid-json\n",
        "{\"type\":\"assistant\",\"timestamp\":\"2026-12-10T10:00:05Z\",\"message\":{\"model\":\"claude-sonnet-4-5\",\"content\":[{\"type\":\"thinking\",\"thinking\":\"Plan carefully\"},{\"type\":\"tool_use\",\"name\":\"read_file\",\"input\":{\"path\":\"lib.rs\"}}]}}\n",
    );
    let chunk1 = b"{\"type\":\"user\",\"timestamp\":\"2026-12-10T10:00:10Z\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"tool_result\",\"content\":\"fn main() {}\"}]}}\n";
    let chunk2 = b"{\"type\":\"assistant\",\"timestamp\":\"2026-12-10T10:00:15Z\",\"message\":{\"model\":\"claude-sonnet-4-5\",\"content\":[{\"type\":\"text\",\"text\":\"All done\"}]}}\n";

    upload_chunk(
        &store,
        &blobs,
        M_A,
        Tool::ClaudeCode,
        "sess-t",
        "a.jsonl",
        0,
        chunk0.as_bytes(),
    )?;
    let key1 = upload_chunk(
        &store,
        &blobs,
        M_A,
        Tool::ClaudeCode,
        "sess-t",
        "a.jsonl",
        1,
        chunk1,
    )?;
    let key2 = upload_chunk(
        &store,
        &blobs,
        M_A,
        Tool::ClaudeCode,
        "sess-t",
        "a.jsonl",
        2,
        chunk2,
    )?;

    // Corrupt chunk 1's blob so SHA-256 fails, and remove a nonexistent chunk 3's blob.
    blobs.overwrite(&key1, b"corrupted-bytes".to_vec())?;
    let key3 = upload_chunk(
        &store,
        &blobs,
        M_A,
        Tool::ClaudeCode,
        "sess-t",
        "a.jsonl",
        3,
        b"{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"missing\"}}\n",
    )?;
    blobs.remove_raw(&key3)?;
    assert!(blobs.exists(&key2)?);

    let transcript = store
        .read_session_transcript(&blobs, M_A, "sess-t", Some(Tool::ClaudeCode))?
        .ok_or("expected transcript")?;
    assert_eq!(transcript.machine_id, M_A);
    assert_eq!(transcript.tool, Tool::ClaudeCode);
    assert_eq!(transcript.session_id, "sess-t");
    assert_eq!(transcript.skipped_chunks, 2);
    assert_eq!(transcript.turns.len(), 4);
    assert_eq!(transcript.turns[0].turn_index, 0);
    assert_eq!(transcript.turns[0].kind, TranscriptTurnKind::Prompt);
    assert_eq!(transcript.turns[0].content, "Build the API");
    assert_eq!(transcript.turns[1].kind, TranscriptTurnKind::Thinking);
    assert_eq!(transcript.turns[1].content, "Plan carefully");
    assert_eq!(
        transcript.turns[1].model.as_deref(),
        Some("claude-sonnet-4-5")
    );
    assert_eq!(transcript.turns[2].kind, TranscriptTurnKind::ToolCall);
    assert_eq!(transcript.turns[2].tool_name.as_deref(), Some("read_file"));
    assert_eq!(transcript.turns[3].kind, TranscriptTurnKind::Reply);
    assert_eq!(transcript.turns[3].content, "All done");
    assert_eq!(transcript.turns[3].turn_index, 3);

    // Ensure sha256_hex helper works cleanly for sanity
    assert_eq!(sha256_hex(b"").len(), 64);
    Ok(())
}

// Covers: R-API-8
#[test]
fn extended_trace_deletion_supports_any_tool_session_and_older_than_preserving_usage() -> TestResult
{
    let dir = TempDir::new()?;
    let blobs = MemBlobs::default();
    let store = open_with_machines(dir.path())?;

    let old_parent = make_event(
        Tool::ClaudeCode,
        "s-old",
        "k1",
        "claude-sonnet-4-5",
        10_000,
        100,
        Some("/w/old"),
        None,
        false,
    )?;
    let old_child = make_event(
        Tool::ClaudeCode,
        "s-old-child",
        "k2",
        "claude-sonnet-4-5",
        12_000,
        100,
        Some("/w/old"),
        Some("s-old"),
        true,
    )?;
    let recent = make_event(
        Tool::Codex,
        "s-recent",
        "k3",
        "gpt-5",
        90_000,
        100,
        Some("/w/new"),
        None,
        false,
    )?;
    store.ingest_events(M_A, &[old_parent, old_child, recent])?;

    let k_old = upload_chunk(
        &store,
        &blobs,
        M_A,
        Tool::ClaudeCode,
        "s-old",
        "old.jsonl",
        0,
        b"{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"ancient zeppelin\"}}\n",
    )?;
    let k_child = upload_chunk(
        &store,
        &blobs,
        M_A,
        Tool::ClaudeCode,
        "s-old-child",
        "child.jsonl",
        0,
        b"{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"child zeppelin\"}}\n",
    )?;
    let k_recent = upload_chunk(
        &store,
        &blobs,
        M_A,
        Tool::Codex,
        "s-recent",
        "new.jsonl",
        0,
        b"{\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"fresh zeppelin\"}}\n",
    )?;
    store.index_pending(&blobs, 100_000)?;

    let usage_before = store.list_usage_events(M_A)?;
    let sessions_before = store.list_sessions(Some(M_A))?;

    let del_old = store.delete_traces(&blobs, &TraceDeletion::OlderThan { before_us: 50_000 })?;
    assert_eq!(del_old.chunks_deleted, 2);
    assert_eq!(del_old.sessions_deleted, 2);
    assert!(!blobs.exists(&k_old)?);
    assert!(!blobs.exists(&k_child)?);
    assert!(blobs.exists(&k_recent)?);
    assert_eq!(
        store
            .search_traces("zeppelin", &SearchFilter::default(), 20)?
            .len(),
        1
    );

    let del_any = store.delete_traces(
        &blobs,
        &TraceDeletion::SessionAnyTool {
            machine_id: M_A.to_owned(),
            session_id: "s-recent".to_owned(),
        },
    )?;
    assert_eq!(del_any.chunks_deleted, 1);
    assert_eq!(del_any.sessions_deleted, 1);
    assert!(!blobs.exists(&k_recent)?);
    assert!(
        store
            .search_traces("zeppelin", &SearchFilter::default(), 20)?
            .is_empty()
    );

    assert_eq!(store.list_usage_events(M_A)?, usage_before);
    assert_eq!(store.list_sessions(Some(M_A))?, sessions_before);
    Ok(())
}

// Covers: R-API-5, R-API-7
#[test]
fn transcript_turns_carry_timestamps_and_named_tool_results_and_traces_flag_tracks_chunks()
-> TestResult {
    let dir = TempDir::new()?;
    let blobs = MemBlobs::default();
    let store = open_with_machines(dir.path())?;

    let traced = make_event(
        Tool::ClaudeCode,
        "sess-traced",
        "k1",
        "claude-sonnet-4-5",
        10_000,
        100,
        None,
        None,
        false,
    )?;
    let untraced = make_event(
        Tool::ClaudeCode,
        "sess-untraced",
        "k2",
        "claude-sonnet-4-5",
        11_000,
        100,
        None,
        None,
        false,
    )?;
    store.ingest_events(M_A, &[traced, untraced])?;

    let raw = concat!(
        "{\"type\":\"user\",\"timestamp\":\"2026-12-10T10:00:00Z\",\"message\":{\"role\":\"user\",\"content\":[",
        "{\"type\":\"tool_result\",\"name\":\"bash\",\"content\":\"ok\"},",
        "{\"type\":\"tool_result\",\"name\":\"\",\"content\":\"anon\"}",
        "]}}\n",
        "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"no ts\"}}\n",
    );
    upload_chunk(
        &store,
        &blobs,
        M_A,
        Tool::ClaudeCode,
        "sess-traced",
        "t.jsonl",
        0,
        raw.as_bytes(),
    )?;

    let transcript = store
        .read_session_transcript(&blobs, M_A, "sess-traced", None)?
        .ok_or("expected transcript")?;
    let ts: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    assert_eq!(transcript.turns.len(), 3);
    assert_eq!(transcript.turns[0].kind, TranscriptTurnKind::ToolOutput);
    assert_eq!(transcript.turns[0].tool_name.as_deref(), Some("bash"));
    assert_eq!(transcript.turns[0].content, "ok");
    assert_eq!(transcript.turns[0].timestamp_us, Some(ts.as_microsecond()));
    assert_eq!(transcript.turns[1].kind, TranscriptTurnKind::ToolOutput);
    assert_eq!(transcript.turns[1].tool_name, None);
    assert_eq!(transcript.turns[1].content, "anon");
    assert_eq!(transcript.turns[2].kind, TranscriptTurnKind::Prompt);
    assert_eq!(transcript.turns[2].timestamp_us, None);

    let with_traces = store.sessions_with_traces()?;
    assert_eq!(
        with_traces.into_iter().collect::<Vec<_>>(),
        vec![(M_A.to_owned(), Tool::ClaudeCode, "sess-traced".to_owned())]
    );
    let detail = store
        .get_session_detail(M_A, "sess-traced", None)?
        .ok_or("traced detail")?;
    assert!(detail.has_traces);
    let detail = store
        .get_session_detail(M_A, "sess-untraced", None)?
        .ok_or("untraced detail")?;
    assert!(!detail.has_traces);
    Ok(())
}

// Covers: R-API-8
#[test]
fn older_than_deletion_removes_old_orphan_chunks_but_keeps_chunks_of_recent_sessions() -> TestResult
{
    let dir = TempDir::new()?;
    let blobs = MemBlobs::default();
    let store = open_with_machines(dir.path())?;

    let recent = make_event(
        Tool::Codex,
        "s-recent",
        "k1",
        "gpt-5",
        90_000,
        100,
        None,
        None,
        false,
    )?;
    store.ingest_events(M_A, &[recent])?;

    let k_orphan = upload_chunk(
        &store,
        &blobs,
        M_A,
        Tool::ClaudeCode,
        "s-orphan",
        "orphan.jsonl",
        0,
        b"{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"orphan\"}}\n",
    )?;
    let k_recent = upload_chunk(
        &store,
        &blobs,
        M_A,
        Tool::Codex,
        "s-recent",
        "recent.jsonl",
        0,
        b"{\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"recent\"}}\n",
    )?;
    store.index_pending(&blobs, 20_000)?;

    let report = store.delete_traces(&blobs, &TraceDeletion::OlderThan { before_us: 50_000 })?;
    assert_eq!(report.chunks_deleted, 1);
    assert!(!blobs.exists(&k_orphan)?);
    assert!(blobs.exists(&k_recent)?);
    let remaining: Vec<String> = store
        .list_trace_chunks(None)?
        .into_iter()
        .map(|c| c.session_id)
        .collect();
    assert_eq!(remaining, vec!["s-recent".to_owned()]);
    Ok(())
}
