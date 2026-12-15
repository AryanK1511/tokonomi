mod common;

use std::collections::BTreeMap;
use std::fs;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use common::{Recorder, client};
use jiff::Timestamp;
use rusqlite::Connection;
use serde_json::Value;
use tempfile::TempDir;
use tokonomi_agent::auth::AgentEndpoint;
use tokonomi_agent::live_config::{ConfigReloadOutcome, LiveConfigLoader};
use tokonomi_agent::syncer::{EventSyncer, JitterRng, SyncOutcome};
use tokonomi_agent::trace_capturer::TraceCapturer;
use tokonomi_agent::trace_syncer::TraceSyncer;
use tokonomi_core::blob::{BlobError, ChunkBlobStore};
use tokonomi_core::config::{CapturePolicy, RedactionPolicy, SyncPolicy};
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent, compute_event_id, sha256_hex};
use tokonomi_core::trace::{CHUNK_TARGET_BYTES, blob_key, decode_chunk, encode_chunk};
use tokonomi_store::SourceCursor;
use tokonomi_store::{NewLocalTraceChunk, TokonomiStore};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const POLICY_BASIC: &str = r#"{"collection_policy":{"traces":true,"tools":["claude_code","codex","antigravity"],"exclude_projects":[],"exclude_trace_projects":[],"redaction":{"enabled":true,"extra_patterns":[]}}}"#;
const POLICY_EXTRA_REDACT: &str = r#"{"collection_policy":{"traces":true,"tools":["claude_code","codex","antigravity"],"exclude_projects":[],"exclude_trace_projects":[],"redaction":{"enabled":true,"extra_patterns":["SECRET_ID_[0-9]+"]}}}"#;

struct FixedRng(u64);

impl JitterRng for FixedRng {
    fn next_u64(&mut self) -> u64 {
        self.0
    }
}

#[derive(Debug, Default)]
struct MemBlobStore {
    blobs: Mutex<BTreeMap<String, Vec<u8>>>,
    fail_puts: AtomicBool,
}

impl MemBlobStore {
    fn set_fail_puts(&self, fail: bool) {
        self.fail_puts.store(fail, Ordering::SeqCst);
    }

    fn overwrite_raw(&self, key: &str, bytes: Vec<u8>) {
        if let Ok(mut map) = self.blobs.lock() {
            map.insert(key.to_owned(), bytes);
        }
    }
}

impl ChunkBlobStore for MemBlobStore {
    fn put(&self, key: &str, bytes: &[u8]) -> Result<(), BlobError> {
        if self.fail_puts.load(Ordering::SeqCst) {
            return Err(BlobError::Io(std::io::Error::other(
                "injected disk failure",
            )));
        }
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
    key: &str,
    project: Option<&str>,
) -> Result<UsageEvent, Box<dyn std::error::Error>> {
    Ok(UsageEvent {
        provider: None,
        billing_observed_us: None,
        billing_method: None,
        plan: None,
        actual_spend_nanodollars: None,
        response_hash: None,
        event_id: compute_event_id(tool, session_id, key),
        tool,
        model: "claude-opus-5-5".to_owned(),
        session_id: session_id.to_owned(),
        is_subagent: false,
        subagent_id: None,
        timestamp: Timestamp::from_second(1_765_000_000)?,
        tokens: TokenCounts {
            input_tokens: 100,
            output_tokens: 25,
            ..TokenCounts::default()
        },
        project: project.map(str::to_owned),
        parent_session_id: None,
    })
}

// Covers: R-LFT-7
#[test]
fn live_config_loader_reloads_valid_changes_and_keeps_last_valid_on_error() -> TestResult {
    let dir = TempDir::new()?;
    let path = dir.path().join("config.json");
    fs::write(
        &path,
        r#"{"capture":{"traces":true,"trace_retention_days":90}}"#,
    )?;

    let mut loader = LiveConfigLoader::load(path.clone())?;
    assert!(loader.active().capture.traces);
    assert_eq!(loader.active().capture.trace_retention_days, Some(90));
    let rev1 = loader.revision().map(str::to_owned);
    assert_eq!(loader.reload_if_changed(), ConfigReloadOutcome::Unchanged);

    // Valid edit triggers reload with a new SHA-256 revision.
    fs::write(
        &path,
        r#"{"capture":{"traces":false,"trace_retention_days":30}}"#,
    )?;
    let reloaded = loader.reload_if_changed();
    assert!(matches!(reloaded, ConfigReloadOutcome::Reloaded { .. }));
    assert_ne!(loader.revision().map(str::to_owned), rev1);
    assert!(!loader.active().capture.traces);
    assert_eq!(loader.active().capture.trace_retention_days, Some(30));

    // Invalid edit keeps last valid config active.
    fs::write(&path, r#"{"capture":{"trace_retention_days":0}}"#)?;
    let rejected = loader.reload_if_changed();
    assert!(matches!(
        rejected,
        ConfigReloadOutcome::RejectedKeptPrevious { .. }
    ));
    assert!(!loader.active().capture.traces);
    assert_eq!(loader.active().capture.trace_retention_days, Some(30));
    Ok(())
}

// Covers: R-LFT-11
#[test]
fn trace_capturer_saves_redacted_zst_chunks_locally_for_jsonl_and_antigravity_without_hub()
-> TestResult {
    let dir = TempDir::new()?;
    let mut store = TokonomiStore::open_in_memory()?;
    let blobs = MemBlobStore::default();
    let local_id = store.local_machine_id()?;
    let policy = tokonomi_integrations::config::default_capture();
    let mut capturer = TraceCapturer::new();

    // 1) Claude JSONL file idle past 5-min tail flush threshold.
    let claude = dir.path().join("sess-1.jsonl");
    fs::write(
        &claude,
        "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"use sk-ant-api03-1234567890abcdef\"}}\n",
    )?;
    let now = Timestamp::now() + jiff::SignedDuration::from_hours(1);
    let out = capturer.capture_jsonl_file(
        &mut store,
        &blobs,
        &policy,
        Tool::ClaudeCode,
        &claude,
        Some("github.com/acme/app"),
        now,
    )?;
    assert_eq!(out.chunks_captured, 1);

    let chunks = store.list_trace_chunks(Some(&local_id))?;
    assert_eq!(chunks.len(), 1);
    let chunk = &chunks[0];
    assert_eq!(chunk.machine_id, local_id);
    assert_eq!(chunk.tool, Tool::ClaudeCode);
    assert_eq!(chunk.session_id, "sess-1");
    assert_eq!(chunk.project.as_deref(), Some("github.com/acme/app"));
    assert_eq!(chunk.synced_at_us, None);
    assert_eq!(chunk.indexed_at_us, None);
    assert_eq!(
        chunk.blob_key,
        blob_key(&local_id, Tool::ClaudeCode, &chunk.source_hash, 0)
    );
    let raw_zst = blobs.get(&chunk.blob_key)?.ok_or("missing local blob")?;
    assert_eq!(sha256_hex(&raw_zst), chunk.sha256);
    let decoded = String::from_utf8(decode_chunk(&raw_zst)?)?;
    assert!(!decoded.contains("sk-ant-api03-1234567890abcdef"));
    assert!(decoded.contains("[REDACTED]"));

    let cursor = store
        .get_trace_cursor(&claude.to_string_lossy())?
        .ok_or("missing trace cursor")?;
    assert_eq!(cursor.next_seq, 1);
    assert_eq!(cursor.source_hash, chunk.source_hash);

    // 2) Antigravity SQLite DB.
    let ag_db = dir.path().join("ag-sess.db");
    let conn = Connection::open(&ag_db)?;
    conn.execute_batch(
        "CREATE TABLE steps (idx INTEGER PRIMARY KEY, data BLOB);
         INSERT INTO steps VALUES (1, x'0a0568656c6c6f');",
    )?;
    drop(conn);
    let ag_out = capturer.capture_antigravity_db(
        &mut store,
        &blobs,
        &policy,
        &ag_db,
        Some("github.com/acme/ag"),
        now,
    )?;
    assert_eq!(ag_out.chunks_captured, 1);
    assert_eq!(store.list_trace_chunks(Some(&local_id))?.len(), 2);
    Ok(())
}

// Covers: R-LFT-12
#[test]
fn trace_capturer_recovers_idempotently_after_blob_write_failure_keeping_source_hash() -> TestResult
{
    let dir = TempDir::new()?;
    let mut store = TokonomiStore::open_in_memory()?;
    let blobs = MemBlobStore::default();
    let local_id = store.local_machine_id()?;
    let policy = tokonomi_integrations::config::default_capture();
    let mut capturer = TraceCapturer::new();

    let claude = dir.path().join("crash.jsonl");
    fs::write(
        &claude,
        "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hello\"}}\n",
    )?;
    let now = Timestamp::now() + jiff::SignedDuration::from_hours(1);

    // First attempt fails during blob write: cursor must stay at byte_offset=0, next_seq=0
    // with the generated source_hash persisted.
    blobs.set_fail_puts(true);
    let first = capturer.capture_jsonl_file(
        &mut store,
        &blobs,
        &policy,
        Tool::ClaudeCode,
        &claude,
        None,
        now,
    );
    assert!(first.is_err());
    let saved_after_fail = store
        .get_trace_cursor(&claude.to_string_lossy())?
        .ok_or("expected persisted source_hash cursor after failure")?;
    assert_eq!(saved_after_fail.byte_offset, 0);
    assert_eq!(saved_after_fail.next_seq, 0);
    assert!(store.list_trace_chunks(Some(&local_id))?.is_empty());

    // Second attempt succeeds and reuses the exact same source_hash and seq=0.
    blobs.set_fail_puts(false);
    let second = capturer.capture_jsonl_file(
        &mut store,
        &blobs,
        &policy,
        Tool::ClaudeCode,
        &claude,
        None,
        now,
    )?;
    assert_eq!(second.chunks_captured, 1);
    let chunks = store.list_trace_chunks(Some(&local_id))?;
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0].source_hash, saved_after_fail.source_hash);
    assert_eq!(chunks[0].seq, 0);
    Ok(())
}

// Covers: R-LFT-13
#[test]
fn trace_capturer_skips_when_traces_disabled_tool_omitted_or_project_excluded() -> TestResult {
    let dir = TempDir::new()?;
    let mut store = TokonomiStore::open_in_memory()?;
    let blobs = MemBlobStore::default();
    let local_id = store.local_machine_id()?;
    let mut capturer = TraceCapturer::new();

    let claude = dir.path().join("blocked.jsonl");
    fs::write(
        &claude,
        "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"secret\"}}\n",
    )?;
    let now = Timestamp::now() + jiff::SignedDuration::from_hours(1);

    // 1) capture.traces = false
    let no_traces = CapturePolicy {
        traces: false,
        ..tokonomi_integrations::config::default_capture()
    };
    let out = capturer.capture_jsonl_file(
        &mut store,
        &blobs,
        &no_traces,
        Tool::ClaudeCode,
        &claude,
        Some("github.com/acme/public"),
        now,
    )?;
    assert_eq!(out.chunks_captured, 0);

    // 2) Tool omitted
    let codex_only = CapturePolicy {
        tools: vec![Tool::Codex],
        ..tokonomi_integrations::config::default_capture()
    };
    let out = capturer.capture_jsonl_file(
        &mut store,
        &blobs,
        &codex_only,
        Tool::ClaudeCode,
        &claude,
        Some("github.com/acme/public"),
        now,
    )?;
    assert_eq!(out.chunks_captured, 0);

    // 3) Project excluded via exclude_projects or exclude_trace_projects
    let excl = CapturePolicy {
        exclude_projects: vec!["github.com/acme/secret".to_owned()],
        exclude_trace_projects: vec!["github.com/acme/no-traces/*".to_owned()],
        ..tokonomi_integrations::config::default_capture()
    };
    for proj in ["github.com/acme/secret", "github.com/acme/no-traces/repo"] {
        let out = capturer.capture_jsonl_file(
            &mut store,
            &blobs,
            &excl,
            Tool::ClaudeCode,
            &claude,
            Some(proj),
            now,
        )?;
        assert_eq!(out.chunks_captured, 0);
    }

    assert!(store.list_trace_chunks(Some(&local_id))?.is_empty());
    assert!(store.get_trace_cursor(&claude.to_string_lossy())?.is_none());
    Ok(())
}

// Covers: R-LFT-14
#[test]
fn captured_usage_and_traces_survive_source_log_deletion_and_sync_later() -> TestResult {
    let dir = TempDir::new()?;
    let mut store = TokonomiStore::open_in_memory()?;
    let blobs = MemBlobStore::default();
    let local_id = store.local_machine_id()?;
    let capture = tokonomi_integrations::config::default_capture();
    let mut capturer = TraceCapturer::new();

    let claude = dir.path().join("day1.jsonl");
    fs::write(
        &claude,
        "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"day 1 work\"}}\n",
    )?;
    let day1 = Timestamp::from_second(1_765_000_000)?;
    let ev = make_event(Tool::ClaudeCode, "day1", "k1", Some("github.com/acme/app"))?;
    store.commit_local_scan_batch(
        &SourceCursor {
            source_path: claude.to_string_lossy().into_owned(),
            file_id: Some("1:1".to_owned()),
            byte_offset: 70,
            last_row_idx: None,
            checkpoint_json: None,
        },
        &[ev],
    )?;
    let cap_out = capturer.capture_jsonl_file(
        &mut store,
        &blobs,
        &capture,
        Tool::ClaudeCode,
        &claude,
        Some("github.com/acme/app"),
        Timestamp::now() + jiff::SignedDuration::from_hours(1),
    )?;
    assert_eq!(cap_out.chunks_captured, 1);

    // Day 31: Claude Code deletes the original source log.
    fs::remove_file(&claude)?;
    assert!(!claude.exists());

    // Day 60: local usage, session, and trace chunks are still intact and upload to a remote Hub.
    assert_eq!(store.list_usage_events(Some(&local_id))?.len(), 1);
    assert_eq!(store.list_sessions(Some(&local_id))?.len(), 1);
    assert_eq!(store.list_trace_chunks(Some(&local_id))?.len(), 1);

    let recorder = Recorder::new(vec![Ok((200, POLICY_BASIC)), Ok((200, POLICY_BASIC))]);
    let mut hub = client(&recorder)?;
    hub.post(AgentEndpoint::Heartbeat, "{}")?;
    let mut syncer = TraceSyncer::new(Instant::now());
    let sync_out = syncer.drain_once(
        &mut store,
        &blobs,
        &mut hub,
        &capture,
        &SyncPolicy::default(),
        false,
        day1 + jiff::SignedDuration::from_hours(24 * 60),
        &mut |_| {},
    )?;
    assert_eq!(sync_out.chunks_uploaded, 1);
    assert!(store.list_local_unsynced_chunks(10)?.is_empty());
    Ok(())
}

// Covers: R-LFT-15
#[test]
fn unified_event_syncer_uploads_only_local_unsynced_allowed_events_never_remote_machines()
-> TestResult {
    let mut store = TokonomiStore::open_in_memory()?;
    store.create_remote_machine("m_remote", "remote-box", b"secret", 1_000)?;

    let local_ok = make_event(
        Tool::ClaudeCode,
        "s1",
        "local-ok",
        Some("github.com/acme/public"),
    )?;
    let local_blocked = make_event(
        Tool::ClaudeCode,
        "s2",
        "local-blocked",
        Some("github.com/acme/secret"),
    )?;
    let remote_ev = make_event(
        Tool::ClaudeCode,
        "s3",
        "remote-ev",
        Some("github.com/acme/public"),
    )?;
    store.commit_local_scan_batch(
        &SourceCursor {
            source_path: "/logs/s1.jsonl".to_owned(),
            file_id: Some("1:1".to_owned()),
            byte_offset: 10,
            last_row_idx: None,
            checkpoint_json: None,
        },
        &[local_ok.clone(), local_blocked],
    )?;
    store.ingest_remote_events("m_remote", std::slice::from_ref(&remote_ev))?;

    let recorder = Recorder::new(vec![Ok((200, POLICY_BASIC)), Ok((200, POLICY_BASIC))]);
    let mut hub = client(&recorder)?;
    let capture = CapturePolicy {
        exclude_projects: vec!["github.com/acme/secret".to_owned()],
        ..tokonomi_integrations::config::default_capture()
    };
    let mut syncer = EventSyncer::new();
    let outcome = syncer.drain_once(
        &mut store,
        &mut hub,
        &capture,
        &SyncPolicy::default(),
        Instant::now(),
        Timestamp::from_second(1_765_000_100)?,
        &mut FixedRng(0),
    )?;
    assert_eq!(
        outcome,
        SyncOutcome::Synced {
            batches_sent: 1,
            events_synced: 1
        }
    );

    let ingests: Vec<_> = recorder
        .requests()
        .into_iter()
        .filter(|r| r.url.ends_with("/api/v1/agent/ingest"))
        .collect();
    assert_eq!(ingests.len(), 1);
    let parsed: Value = serde_json::from_slice(&ingests[0].body)?;
    let uploaded = parsed["events"].as_array().ok_or("events array")?;
    assert_eq!(uploaded.len(), 1);
    assert_eq!(
        uploaded[0]["event_id"].as_str(),
        Some(local_ok.event_id.as_str())
    );
    assert_ne!(
        uploaded[0]["event_id"].as_str(),
        Some(remote_ev.event_id.as_str())
    );
    Ok(())
}

// Covers: R-LFT-16
#[test]
fn trace_syncer_uploads_only_local_unsynced_chunks_in_order_with_backfill_throttle() -> TestResult {
    let mut store = TokonomiStore::open_in_memory()?;
    let blobs = MemBlobStore::default();
    let local_id = store.local_machine_id()?;
    store.create_remote_machine("m_remote", "remote-box", b"secret", 1_000)?;

    // Build two large-ish local chunks so backfill throttling produces a non-zero sleep,
    // plus one remote chunk that must never be uploaded.
    let payload_a = vec![b'a'; CHUNK_TARGET_BYTES + 128];
    let zst_a = encode_chunk(&payload_a)?.compressed;
    let zst_b = encode_chunk(b"{\"type\":\"user\"}\n")?.compressed;
    let hash = "1111111111111111111111111111111111111111111111111111111111111111";
    let key0 = blob_key(&local_id, Tool::ClaudeCode, hash, 0);
    let key1 = blob_key(&local_id, Tool::ClaudeCode, hash, 1);
    let remote_key = blob_key("m_remote", Tool::ClaudeCode, hash, 0);
    blobs.put(&key0, &zst_a)?;
    blobs.put(&key1, &zst_b)?;
    blobs.put(&remote_key, &zst_b)?;

    store.commit_local_trace_batch(
        &tokonomi_store::TraceCursor {
            source_path: "/logs/s1.jsonl".to_owned(),
            file_id: Some("1:1".to_owned()),
            byte_offset: 100,
            last_row_idx: None,
            last_meta_idx: None,
            next_seq: 2,
            source_hash: hash.to_owned(),
        },
        &[
            NewLocalTraceChunk {
                tool: Tool::ClaudeCode,
                session_id: "s1".to_owned(),
                source_hash: hash.to_owned(),
                seq: 0,
                sha256: sha256_hex(&zst_a),
                blob_key: key0,
                compressed_bytes: u64::try_from(zst_a.len()).unwrap_or(0),
                parser_version: 1,
                captured_at_us: 1_000,
                project: Some("github.com/acme/app".to_owned()),
            },
            NewLocalTraceChunk {
                tool: Tool::ClaudeCode,
                session_id: "s1".to_owned(),
                source_hash: hash.to_owned(),
                seq: 1,
                sha256: sha256_hex(&zst_b),
                blob_key: key1,
                compressed_bytes: u64::try_from(zst_b.len()).unwrap_or(0),
                parser_version: 1,
                captured_at_us: 2_000,
                project: Some("github.com/acme/app".to_owned()),
            },
        ],
    )?;
    store.put_remote_trace_chunk(
        "m_remote",
        &NewLocalTraceChunk {
            tool: Tool::ClaudeCode,
            session_id: "s-rem".to_owned(),
            source_hash: hash.to_owned(),
            seq: 0,
            sha256: sha256_hex(&zst_b),
            blob_key: remote_key,
            compressed_bytes: u64::try_from(zst_b.len()).unwrap_or(0),
            parser_version: 1,
            captured_at_us: 500,
            project: None,
        },
    )?;

    let recorder = Recorder::new(vec![
        Ok((200, POLICY_BASIC)),
        Ok((200, POLICY_BASIC)),
        Ok((503, "")),
    ]);
    let mut hub = client(&recorder)?;
    hub.post(AgentEndpoint::Heartbeat, "{}")?;
    let mut sleeps = Vec::new();
    let mut syncer = TraceSyncer::new(Instant::now());
    let outcome = syncer.drain_once(
        &mut store,
        &blobs,
        &mut hub,
        &tokonomi_integrations::config::default_capture(),
        &SyncPolicy::default(),
        true,
        Timestamp::from_second(1_765_000_000)?,
        &mut |d: Duration| sleeps.push(d),
    )?;
    // Chunk 0 got HTTP 200 (marked synced); chunk 1 got HTTP 503 (remains unsynced).
    assert_eq!(outcome.chunks_uploaded, 1);
    let uploads: Vec<_> = recorder
        .requests()
        .into_iter()
        .filter(|r| r.url.ends_with("/api/v1/agent/traces/chunks"))
        .collect();
    assert_eq!(uploads.len(), 2);
    assert_eq!(uploads[0].header("X-Tokonomi-Seq"), Some("0"));
    assert_eq!(uploads[1].header("X-Tokonomi-Seq"), Some("1"));
    assert_eq!(store.list_local_unsynced_chunks(10)?.len(), 1);
    assert_eq!(store.list_local_unsynced_chunks(10)?[0].seq, 1);
    Ok(())
}

// Covers: R-LFT-17
#[test]
fn trace_syncer_streams_verbatim_when_policy_matches_and_reredacts_in_memory_when_remote_is_stricter()
-> TestResult {
    let mut store = TokonomiStore::open_in_memory()?;
    let blobs = MemBlobStore::default();
    let local_id = store.local_machine_id()?;

    let raw = b"{\"type\":\"user\",\"content\":\"ticket SECRET_ID_4242\"}\n";
    let local_zst = encode_chunk(raw)?.compressed;
    let local_sha = sha256_hex(&local_zst);
    let hash = "2222222222222222222222222222222222222222222222222222222222222222";
    let key = blob_key(&local_id, Tool::ClaudeCode, hash, 0);
    blobs.put(&key, &local_zst)?;

    store.commit_local_trace_batch(
        &tokonomi_store::TraceCursor {
            source_path: "/logs/r.jsonl".to_owned(),
            file_id: Some("1:1".to_owned()),
            byte_offset: 50,
            last_row_idx: None,
            last_meta_idx: None,
            next_seq: 1,
            source_hash: hash.to_owned(),
        },
        &[NewLocalTraceChunk {
            tool: Tool::ClaudeCode,
            session_id: "r".to_owned(),
            source_hash: hash.to_owned(),
            seq: 0,
            sha256: local_sha.clone(),
            blob_key: key.clone(),
            compressed_bytes: u64::try_from(local_zst.len()).unwrap_or(0),
            parser_version: 1,
            captured_at_us: 1_000,
            project: None,
        }],
    )?;

    // Case 1: Remote policy is no stricter than local -> uploaded bytes and SHA-256 match stored blob verbatim.
    let rec_same = Recorder::new(vec![Ok((200, POLICY_BASIC)), Ok((200, POLICY_BASIC))]);
    let mut hub_same = client(&rec_same)?;
    hub_same.post(AgentEndpoint::Heartbeat, "{}")?;
    let mut syncer = TraceSyncer::new(Instant::now());
    syncer.drain_once(
        &mut store,
        &blobs,
        &mut hub_same,
        &tokonomi_integrations::config::default_capture(),
        &SyncPolicy::default(),
        false,
        Timestamp::from_second(1_765_000_000)?,
        &mut |_| {},
    )?;
    let req_same = rec_same
        .requests()
        .into_iter()
        .find(|r| r.url.ends_with("/api/v1/agent/traces/chunks"))
        .ok_or("expected upload")?;
    assert_eq!(req_same.body, local_zst);
    assert_eq!(
        req_same.header("X-Tokonomi-Sha256"),
        Some(local_sha.as_str())
    );

    // Reset sync state, then upload to a Hub requiring stricter extra_patterns.
    store.reset_local_sync_state()?;
    let rec_strict = Recorder::new(vec![
        Ok((200, POLICY_EXTRA_REDACT)),
        Ok((200, POLICY_EXTRA_REDACT)),
    ]);
    let mut hub_strict = client(&rec_strict)?;
    hub_strict.post(AgentEndpoint::Heartbeat, "{}")?;
    let local_capture = CapturePolicy {
        redaction: RedactionPolicy {
            enabled: true,
            extra_patterns: Vec::new(),
        },
        ..tokonomi_integrations::config::default_capture()
    };
    syncer.drain_once(
        &mut store,
        &blobs,
        &mut hub_strict,
        &local_capture,
        &SyncPolicy::default(),
        false,
        Timestamp::from_second(1_765_000_000)?,
        &mut |_| {},
    )?;
    let req_strict = rec_strict
        .requests()
        .into_iter()
        .find(|r| r.url.ends_with("/api/v1/agent/traces/chunks"))
        .ok_or("expected re-redacted upload")?;
    let uploaded_text = String::from_utf8(decode_chunk(&req_strict.body)?)?;
    assert!(!uploaded_text.contains("SECRET_ID_4242"));
    assert!(uploaded_text.contains("[REDACTED]"));
    assert_eq!(
        req_strict.header("X-Tokonomi-Sha256"),
        Some(sha256_hex(&req_strict.body).as_str())
    );
    // Local blob on disk and stored SHA-256 remain unchanged.
    assert_eq!(blobs.get(&key)?, Some(local_zst));
    assert_eq!(
        store.list_trace_chunks(Some(&local_id))?[0].sha256,
        local_sha
    );
    Ok(())
}

// Covers: R-LFT-18
#[test]
fn trace_syncer_warns_and_skips_missing_or_corrupt_local_blobs_without_stalling() -> TestResult {
    let mut store = TokonomiStore::open_in_memory()?;
    let blobs = MemBlobStore::default();
    let local_id = store.local_machine_id()?;

    let good_zst = encode_chunk(b"{\"type\":\"user\",\"content\":\"ok\"}\n")?.compressed;
    let hash = "3333333333333333333333333333333333333333333333333333333333333333";
    let key_missing = blob_key(&local_id, Tool::ClaudeCode, hash, 0);
    let key_corrupt = blob_key(&local_id, Tool::ClaudeCode, hash, 1);
    let key_good = blob_key(&local_id, Tool::ClaudeCode, hash, 2);

    // key_missing absent; key_corrupt has mismatched bytes; key_good is intact.
    blobs.overwrite_raw(&key_corrupt, b"corrupted-bytes".to_vec());
    blobs.put(&key_good, &good_zst)?;

    store.commit_local_trace_batch(
        &tokonomi_store::TraceCursor {
            source_path: "/logs/c.jsonl".to_owned(),
            file_id: Some("1:1".to_owned()),
            byte_offset: 100,
            last_row_idx: None,
            last_meta_idx: None,
            next_seq: 3,
            source_hash: hash.to_owned(),
        },
        &[
            NewLocalTraceChunk {
                tool: Tool::ClaudeCode,
                session_id: "c".to_owned(),
                source_hash: hash.to_owned(),
                seq: 0,
                sha256: sha256_hex(&good_zst),
                blob_key: key_missing,
                compressed_bytes: 10,
                parser_version: 1,
                captured_at_us: 1_000,
                project: None,
            },
            NewLocalTraceChunk {
                tool: Tool::ClaudeCode,
                session_id: "c".to_owned(),
                source_hash: hash.to_owned(),
                seq: 1,
                sha256: sha256_hex(&good_zst),
                blob_key: key_corrupt,
                compressed_bytes: 10,
                parser_version: 1,
                captured_at_us: 2_000,
                project: None,
            },
            NewLocalTraceChunk {
                tool: Tool::ClaudeCode,
                session_id: "c".to_owned(),
                source_hash: hash.to_owned(),
                seq: 2,
                sha256: sha256_hex(&good_zst),
                blob_key: key_good,
                compressed_bytes: u64::try_from(good_zst.len()).unwrap_or(0),
                parser_version: 1,
                captured_at_us: 3_000,
                project: None,
            },
        ],
    )?;

    let recorder = Recorder::new(vec![Ok((200, POLICY_BASIC)), Ok((200, POLICY_BASIC))]);
    let mut hub = client(&recorder)?;
    hub.post(AgentEndpoint::Heartbeat, "{}")?;
    let mut syncer = TraceSyncer::new(Instant::now());
    let out = syncer.drain_once(
        &mut store,
        &blobs,
        &mut hub,
        &tokonomi_integrations::config::default_capture(),
        &SyncPolicy::default(),
        false,
        Timestamp::from_second(1_765_000_000)?,
        &mut |_| {},
    )?;
    assert_eq!(out.chunks_uploaded, 1);
    assert_eq!(out.chunks_skipped, 2);
    assert_eq!(out.warnings.len(), 2);
    Ok(())
}

// Covers: R-LFT-11 R-CL-2 R-CX-1 R-CX-4 R-AGNT-13
#[test]
fn trace_archive_uses_recorded_session_ids_even_when_filenames_differ() -> TestResult {
    let dir = TempDir::new()?;
    let mut store = TokonomiStore::open_in_memory()?;
    let blobs = MemBlobStore::default();
    let capture = tokonomi_integrations::config::default_capture();
    let now = Timestamp::now() + jiff::SignedDuration::from_hours(1);
    for (tool, path, line, id) in [
        (
            Tool::Codex,
            "rollout-2026-01-01-00000000-0000-0000-0000-000000000000.jsonl",
            r#"{"type":"session_meta","payload":{"session_id":"codex-child","source":{"subagent":{"thread_spawn":{"parent_thread_id":"parent"}}}}}"#,
            "codex-child",
        ),
        (
            Tool::ClaudeCode,
            "parent/subagents/agent-a.jsonl",
            r#"{"type":"assistant","sessionId":"claude-child"}"#,
            "claude-child",
        ),
        (
            Tool::ClaudeCode,
            "parent/subagents/agent-b.jsonl",
            r#"{"type":"assistant","sessionId":"parent"}"#,
            "parent",
        ),
        (
            Tool::ClaudeCode,
            "parent/subagents/agent-c.jsonl",
            r#"{"type":"assistant","agentId":"worker"}"#,
            "parent",
        ),
    ] {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().ok_or("parent directory")?)?;
        fs::write(&path, format!("{line}\n"))?;
        let result = TraceCapturer::new()
            .capture_jsonl_file(&mut store, &blobs, &capture, tool, &path, None, now)?;
        assert_eq!(result.chunks_captured, 1);
        let cursor = store
            .get_trace_cursor(&path.to_string_lossy())?
            .ok_or("trace cursor")?;
        let chunks = store.list_trace_chunks(None)?;
        let chunk = chunks
            .iter()
            .find(|c| c.source_hash == cursor.source_hash)
            .ok_or("chunk")?;
        assert_eq!(chunk.session_id, id);
        if tool == Tool::Codex {
            let metadata = tokonomi_agent::trace_source::extract_jsonl_source_metadata(tool, &path);
            assert_eq!(metadata.parent_session_id.as_deref(), Some("parent"));
        }
    }
    assert_eq!(store.list_trace_chunks(None)?.len(), 4);
    Ok(())
}

// Covers: R-SYNC-1 R-SYNC-2 R-SYNC-3 R-LFT-9 R-LFT-15
#[test]
fn offline_history_retries_preserve_each_response_and_exclude_local_context() -> TestResult {
    use tokonomi_core::model::BillingMethod;
    let dir = TempDir::new()?;
    let path = dir.path().join("db");
    let mut first = make_event(Tool::Codex, "s", "1", None)?;
    first.provider = Some("openai".into());
    first.model = "gpt-5".into();
    first.billing_method = Some(BillingMethod::Subscription);
    first.plan = Some("plus".into());
    let mut second = make_event(Tool::Codex, "s", "2", None)?;
    second.provider = Some("openrouter".into());
    second.billing_method = Some(BillingMethod::Api);
    second.actual_spend_nanodollars = Some(0);
    let mut expected = [first, second];
    expected.sort_by(|a, b| a.event_id.cmp(&b.event_id));
    TokonomiStore::open(&path)?.commit_local_scan_batch(
        &SourceCursor {
            source_path: "/private/home/account@example.org/log.jsonl".into(),
            checkpoint_json: Some(
                r#"{"subscription_id":"local-mapping","cost":123,"api_key":"private"}"#.into(),
            ),
            ..Default::default()
        },
        &expected,
    )?;
    let mut store = TokonomiStore::open(&path)?;
    let recorder = Recorder::new(vec![
        Ok((200, POLICY_BASIC)),
        Err("lost ingest response"),
        Ok((200, POLICY_BASIC)),
    ]);
    let mut hub = client(&recorder)?;
    let now = Instant::now();
    let mut syncer = EventSyncer::new();
    let mut drain = |store: &mut TokonomiStore, usage, elapsed| {
        syncer.drain_once(
            store,
            &mut hub,
            &tokonomi_integrations::config::default_capture(),
            &SyncPolicy {
                usage,
                traces: false,
            },
            now + Duration::from_secs(elapsed),
            Timestamp::now(),
            &mut FixedRng(0),
        )
    };
    assert_eq!(drain(&mut store, false, 0)?, SyncOutcome::Idle);
    assert_eq!(store.list_local_unsynced_events(10)?.len(), 2);
    assert!(matches!(
        drain(&mut store, true, 1)?,
        SyncOutcome::RetryScheduled { .. }
    ));
    assert_eq!(store.list_local_unsynced_events(10)?.len(), 2);
    assert_eq!(
        drain(&mut store, true, 90)?,
        SyncOutcome::Synced {
            batches_sent: 1,
            events_synced: 2
        }
    );
    assert_eq!(drain(&mut store, true, 91)?, SyncOutcome::Idle);
    assert!(store.list_local_unsynced_events(10)?.is_empty());
    assert_eq!(store.list_usage_events(None)?.len(), 2);
    let calls = recorder.requests();
    let ingests: Vec<_> = calls
        .iter()
        .filter(|r| r.url.ends_with("/ingest"))
        .collect();
    assert_eq!(ingests.len(), 2);
    assert_eq!(ingests[0].body, ingests[1].body);
    assert_eq!(
        serde_json::from_slice::<Value>(&ingests[0].body)?,
        serde_json::json!({"events":expected})
    );
    let mut remote = TokonomiStore::open_in_memory()?;
    remote.create_remote_machine("m_remote", "laptop", b"secret", 1_000)?;
    for request in ingests {
        let body: Value = serde_json::from_slice(&request.body)?;
        let events: Vec<UsageEvent> = serde_json::from_value(body["events"].clone())?;
        remote.ingest_remote_events("m_remote", &events)?;
    }
    let uploaded = remote.list_usage_events(Some("m_remote"))?;
    assert_eq!(uploaded.len(), 2);
    assert_eq!(
        uploaded.iter().map(|(_, e)| e.tokens.total()).sum::<u64>(),
        250
    );
    Ok(())
}

// Covers: R-SYNC-1 R-SYNC-3 R-LFT-9 R-LFT-11 R-LFT-16
#[test]
fn prior_trace_history_can_retry_with_capture_and_usage_upload_disabled() -> TestResult {
    let dir = TempDir::new()?;
    let mut store = TokonomiStore::open_in_memory()?;
    let blobs = MemBlobStore::default();
    let path = dir.path().join("history.jsonl");
    fs::write(&path, "{\"type\":\"user\"}\n")?;
    let mut capture = tokonomi_integrations::config::default_capture();
    let now = Timestamp::now() + jiff::SignedDuration::from_hours(1);
    let mut capturer = TraceCapturer::new();
    let mut read = |store: &mut TokonomiStore, policy: &CapturePolicy| {
        capturer.capture_jsonl_file(store, &blobs, policy, Tool::ClaudeCode, &path, None, now)
    };
    assert_eq!(read(&mut store, &capture)?.chunks_captured, 1);
    capture.traces = false;
    fs::write(&path, "{\"type\":\"user\"}\n{\"type\":\"assistant\"}\n")?;
    assert_eq!(read(&mut store, &capture)?.chunks_captured, 0);
    fs::remove_file(path)?;
    let recorder = Recorder::new(vec![
        Ok((200, POLICY_BASIC)),
        Err("lost upload response"),
        Ok((200, POLICY_BASIC)),
    ]);
    let mut hub = client(&recorder)?;
    hub.post(AgentEndpoint::Heartbeat, "{}")?;
    let mut syncer = TraceSyncer::new(Instant::now());
    let mut drain = |store: &mut TokonomiStore, traces| {
        syncer.drain_once(
            store,
            &blobs,
            &mut hub,
            &capture,
            &SyncPolicy {
                usage: false,
                traces,
            },
            false,
            now,
            &mut |_| {},
        )
    };
    assert_eq!(drain(&mut store, false)?.chunks_uploaded, 0);
    assert_eq!(recorder.requests().len(), 1);
    assert_eq!(drain(&mut store, true)?.chunks_uploaded, 0);
    assert_eq!(store.list_local_unsynced_chunks(10)?.len(), 1);
    assert_eq!(drain(&mut store, true)?.chunks_uploaded, 1);
    assert_eq!(drain(&mut store, true)?.chunks_uploaded, 0);
    let requests = recorder.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[1].headers, requests[2].headers);
    assert_eq!(requests[1].body, requests[2].body);
    let chunks = store.list_trace_chunks(None)?;
    assert_eq!(chunks.len(), 1);
    assert_eq!(
        requests[1].header("X-Tokonomi-Source-Hash"),
        Some(chunks[0].source_hash.as_str())
    );
    assert_eq!(requests[1].header("X-Tokonomi-Seq"), Some("0"));
    assert_eq!(decode_chunk(&requests[1].body)?, b"{\"type\":\"user\"}\n");
    Ok(())
}

// Covers: R-AGNT-13 R-LFT-9 R-LFT-11 R-LFT-13 R-CX-4 INV-2
#[test]
fn child_first_scan_inherits_parent_project_before_applying_exclusions() -> TestResult {
    use tokonomi_agent::config::SourcesConfig;
    use tokonomi_agent::scanner::{Collector, scan_into_store};
    let dir = TempDir::new()?;
    let sources = SourcesConfig::from([(Tool::Codex, vec![dir.path().to_owned()])]);
    let blobs = MemBlobStore::default();
    let mut capture = tokonomi_integrations::config::default_capture();
    capture.exclude_projects.push("/work/private".into());
    for (name, meta) in [
        (
            "a-child",
            r#"{"id":"child","source":{"subagent":{"thread_spawn":{"parent_thread_id":"parent"}}}}"#,
        ),
        (
            "b-parent",
            r#"{"id":"parent","source":{"subagent":{"thread_spawn":{"parent_thread_id":"grandparent"}}}}"#,
        ),
        (
            "c-grandparent",
            r#"{"id":"grandparent","source":{"subagent":{"thread_spawn":{"parent_thread_id":"root"}}}}"#,
        ),
        ("d-root", r#"{"id":"root","cwd":"/work/private"}"#),
    ] {
        let path = dir.path().join(format!("{name}.jsonl"));
        fs::write(
            &path,
            format!(
                "{{\"type\":\"session_meta\",\"payload\":{meta}}}\n{}\n{}\n",
                r#"{"type":"turn_context","payload":{"model":"gpt-5"}}"#,
                r#"{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":3}}}}"#
            ),
        )?;
        fs::File::open(&path)?.set_modified(std::time::UNIX_EPOCH)?;
    }
    for with_traces in [false, true] {
        let mut store = TokonomiStore::open_in_memory()?;
        if with_traces {
            Collector::new(&store)?
                .scan_and_capture(&mut store, &sources, None, &blobs, &capture)?;
        } else {
            scan_into_store(&mut store, &sources)?;
        }
        let events = store.list_local_unsynced_events(10)?;
        assert_eq!(events.len(), 4);
        assert!(
            events
                .iter()
                .all(|event| event.project.as_deref() == Some("/work/private")),
            "{events:#?}"
        );
        let child = events
            .iter()
            .find(|e| e.session_id == "child")
            .ok_or("missing child")?;
        assert_eq!(child.parent_session_id.as_deref(), Some("parent"));
        assert_eq!(
            child.event_id,
            compute_event_id(Tool::Codex, "child", "seq:0")
        );
        assert_eq!(child.project.as_deref(), Some("/work/private"));
        assert!(store.list_trace_chunks(None)?.is_empty());
        let recorder = Recorder::new(vec![Ok((200, POLICY_BASIC))]);
        EventSyncer::new().drain_once(
            &mut store,
            &mut client(&recorder)?,
            &capture,
            &SyncPolicy::default(),
            Instant::now(),
            Timestamp::now(),
            &mut FixedRng(0),
        )?;
        assert_eq!(recorder.requests().len(), 1);
        assert!(recorder.requests()[0].url.ends_with("/heartbeat"));
    }
    Ok(())
}
