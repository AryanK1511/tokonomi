mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::{POLICY_ALL, POLICY_CLAUDE_ONLY, POLICY_NO_TRACES, Recorder, Request, client};
use jiff::Timestamp;
use rusqlite::Connection;
use tokonomi_agent::auth::HubClient;
use tokonomi_agent::syncer::EventSyncer;
use tokonomi_agent::trace_shipper::{TraceShipper, session_id_for};
use tokonomi_core::model::{Tool, sha256_hex};
use tokonomi_core::trace::decode_chunk;
use tokonomi_store::store::LocalStore;

const LIVE: bool = false;
const BACKFILL: bool = true;

fn later() -> Timestamp {
    Timestamp::now() + jiff::SignedDuration::from_hours(1)
}

fn with_policy(
    recorder: &Recorder,
    store: &mut LocalStore,
) -> Result<HubClient, Box<dyn std::error::Error>> {
    let mut hub = client(recorder)?;
    EventSyncer::new().drain_once(
        store,
        &mut hub,
        |_| None,
        Instant::now(),
        Timestamp::UNIX_EPOCH,
        &mut tokonomi_agent::syncer::SystemJitterRng,
    )?;
    Ok(hub)
}

fn ship(
    shipper: &mut TraceShipper,
    store: &mut LocalStore,
    hub: &mut HubClient,
    tool: Tool,
    path: &Path,
    now: Timestamp,
) -> Result<u64, Box<dyn std::error::Error>> {
    Ok(shipper
        .ship_jsonl_file(store, hub, tool, path, LIVE, now, &mut |_| {})?
        .chunks_uploaded)
}

fn chunk_uploads(recorder: &Recorder) -> Vec<Request> {
    recorder
        .requests()
        .into_iter()
        .filter(|r| r.url.ends_with("/api/v1/agent/traces/chunks"))
        .collect()
}

fn plain(request: &Request) -> Result<String, Box<dyn std::error::Error>> {
    Ok(String::from_utf8(decode_chunk(&request.body)?)?)
}

// Covers: R-AGNT-18
#[test]
fn jsonl_holds_recent_lines_flushes_when_idle_and_never_ships_partial_lines()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::TempDir::new()?;
    let path = dir.path().join("s1.jsonl");
    std::fs::write(&path, "{\"a\":1}\n{\"b\":2}\n{\"partial\"")?;
    let mut store = LocalStore::open_in_memory()?;
    let recorder = Recorder::new(vec![Ok((200, POLICY_ALL))]);
    let mut hub = with_policy(&recorder, &mut store)?;
    let mut shipper = TraceShipper::new(Instant::now());
    let key = path.to_string_lossy().into_owned();

    assert_eq!(
        ship(
            &mut shipper,
            &mut store,
            &mut hub,
            Tool::ClaudeCode,
            &path,
            Timestamp::now()
        )?,
        0
    );
    assert_eq!(store.get_trace_cursor(&key)?, None);

    assert_eq!(
        ship(
            &mut shipper,
            &mut store,
            &mut hub,
            Tool::ClaudeCode,
            &path,
            later()
        )?,
        1
    );
    let cursor = store.get_trace_cursor(&key)?.ok_or("cursor saved")?;
    assert_eq!((cursor.byte_offset, cursor.next_seq), (16, 1));
    assert_eq!(
        plain(&chunk_uploads(&recorder)[0])?,
        "{\"a\":1}\n{\"b\":2}\n"
    );

    std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .and_then(|mut f| std::io::Write::write_all(&mut f, b":3}\n"))?;
    assert_eq!(
        ship(
            &mut shipper,
            &mut store,
            &mut hub,
            Tool::ClaudeCode,
            &path,
            later()
        )?,
        1
    );
    let uploads = chunk_uploads(&recorder);
    assert_eq!(plain(&uploads[1])?, "{\"partial\":3}\n");
    assert_eq!(uploads[1].header("X-Tokonomi-Seq"), Some("1"));
    assert_eq!(
        store.get_trace_cursor(&key)?.ok_or("cursor")?.byte_offset,
        30
    );
    Ok(())
}

fn antigravity_db(path: &Path, rows: &[i64]) -> Result<(), rusqlite::Error> {
    let conn = Connection::open(path)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS steps (idx INTEGER PRIMARY KEY, data BLOB);
         CREATE TABLE IF NOT EXISTS gen_metadata (idx INTEGER PRIMARY KEY, data BLOB);",
    )?;
    for idx in rows {
        conn.execute("INSERT INTO steps (idx, data) VALUES (?1, x'0801')", [idx])?;
    }
    conn.execute(
        "INSERT OR IGNORE INTO gen_metadata (idx, data) VALUES (1, x'1001')",
        [],
    )?;
    Ok(())
}

// Covers: R-AGNT-19
#[test]
fn antigravity_exports_only_rows_after_the_cursor() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::TempDir::new()?;
    let db = dir.path().join("cascade-1.db");
    antigravity_db(&db, &[1, 2])?;
    let mut store = LocalStore::open_in_memory()?;
    let recorder = Recorder::new(vec![Ok((200, POLICY_ALL))]);
    let mut hub = with_policy(&recorder, &mut store)?;
    let mut shipper = TraceShipper::new(Instant::now());

    let first = shipper.ship_antigravity_db(
        &mut store,
        &mut hub,
        &db,
        LIVE,
        Timestamp::now(),
        &mut |_| {},
    )?;
    assert_eq!(first.chunks_uploaded, 1);
    let cursor = store
        .get_trace_cursor(&db.to_string_lossy())?
        .ok_or("cursor saved")?;
    assert_eq!(
        (cursor.last_row_idx, cursor.last_meta_idx),
        (Some(2), Some(1))
    );

    antigravity_db(&db, &[3])?;
    shipper.ship_antigravity_db(
        &mut store,
        &mut hub,
        &db,
        LIVE,
        Timestamp::now(),
        &mut |_| {},
    )?;
    let uploads = chunk_uploads(&recorder);
    let second = plain(&uploads[1])?;
    assert_eq!(second.lines().count(), 1);
    assert!(second.contains("\"table\":\"steps\"") && second.contains("\"idx\":3"));
    assert_eq!(
        uploads[1].header("X-Tokonomi-Session-Id"),
        Some("cascade-1")
    );
    Ok(())
}

// Covers: R-AGNT-20
#[test]
fn uploads_are_redacted_encoded_and_labelled() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::TempDir::new()?;
    let uuid = "0199a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b";
    let path = dir
        .path()
        .join(format!("rollout-2026-12-09T10-00-00-{uuid}.jsonl"));
    std::fs::write(&path, "{\"msg\":\"FOO_123 tks_abcdef\"}\n")?;
    let mut store = LocalStore::open_in_memory()?;
    let recorder = Recorder::new(vec![Ok((200, POLICY_ALL))]);
    let mut hub = with_policy(&recorder, &mut store)?;
    ship(
        &mut TraceShipper::new(Instant::now()),
        &mut store,
        &mut hub,
        Tool::Codex,
        &path,
        later(),
    )?;

    let upload = &chunk_uploads(&recorder)[0];
    let text = plain(upload)?;
    assert!(
        !text.contains("FOO_123") && !text.contains("tks_abcdef"),
        "{text}"
    );
    assert!(text.contains("[REDACTED]"));
    assert_eq!(upload.bearer.as_deref(), Some("tks_secret"));
    assert_eq!(upload.header("X-Tokonomi-Tool"), Some("codex"));
    assert_eq!(upload.header("X-Tokonomi-Session-Id"), Some(uuid));
    assert_eq!(upload.header("X-Tokonomi-Seq"), Some("0"));
    assert_eq!(
        upload.header("X-Tokonomi-Sha256"),
        Some(sha256_hex(&upload.body).as_str())
    );
    let cursor = store
        .get_trace_cursor(&path.to_string_lossy())?
        .ok_or("cursor")?;
    assert_eq!(
        upload.header("X-Tokonomi-Source-Hash"),
        Some(cursor.source_hash.as_str())
    );
    assert_eq!(
        session_id_for(Tool::ClaudeCode, Path::new("/p/abc.jsonl")),
        "abc"
    );
    Ok(())
}

// Covers: R-AGNT-21
#[test]
fn failed_upload_keeps_cursor_so_retry_reuses_seq_and_source_hash()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::TempDir::new()?;
    let path = dir.path().join("s1.jsonl");
    std::fs::write(&path, "{\"a\":1}\n")?;
    let mut store = LocalStore::open_in_memory()?;
    let recorder = Recorder::new(vec![Ok((200, POLICY_ALL)), Ok((503, "")), Err("offline")]);
    let mut hub = with_policy(&recorder, &mut store)?;
    let mut shipper = TraceShipper::new(Instant::now());
    let key = path.to_string_lossy().into_owned();

    assert_eq!(
        ship(
            &mut shipper,
            &mut store,
            &mut hub,
            Tool::ClaudeCode,
            &path,
            later()
        )?,
        0
    );
    let saved = store
        .get_trace_cursor(&key)?
        .ok_or("cursor persisted before upload")?;
    assert_eq!((saved.byte_offset, saved.next_seq), (0, 0));
    assert_eq!(
        ship(
            &mut shipper,
            &mut store,
            &mut hub,
            Tool::ClaudeCode,
            &path,
            later()
        )?,
        0
    );
    assert_eq!(store.get_trace_cursor(&key)?, Some(saved.clone()));
    assert_eq!(
        ship(
            &mut shipper,
            &mut store,
            &mut hub,
            Tool::ClaudeCode,
            &path,
            later()
        )?,
        1
    );

    let uploads = chunk_uploads(&recorder);
    assert_eq!(uploads.len(), 3);
    for upload in &uploads {
        assert_eq!(upload.header("X-Tokonomi-Seq"), Some("0"));
        assert_eq!(
            upload.header("X-Tokonomi-Source-Hash"),
            Some(saved.source_hash.as_str())
        );
    }
    assert_eq!(
        store.get_trace_cursor(&key)?.ok_or("cursor")?.byte_offset,
        8
    );
    Ok(())
}

// Covers: R-AGNT-22
#[test]
fn policy_without_traces_or_tool_sends_no_chunks() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::TempDir::new()?;
    let path = dir.path().join("s1.jsonl");
    std::fs::write(&path, "{\"a\":1}\n")?;
    let db = dir.path().join("c.db");
    antigravity_db(&db, &[1])?;

    for (policy, tool) in [
        (POLICY_NO_TRACES, Tool::ClaudeCode),
        (POLICY_CLAUDE_ONLY, Tool::Codex),
    ] {
        let mut store = LocalStore::open_in_memory()?;
        let recorder = Recorder::new(vec![Ok((200, policy))]);
        let mut hub = with_policy(&recorder, &mut store)?;
        let mut shipper = TraceShipper::new(Instant::now());
        assert_eq!(
            ship(&mut shipper, &mut store, &mut hub, tool, &path, later())?,
            0
        );
        let ag =
            shipper.ship_antigravity_db(&mut store, &mut hub, &db, LIVE, later(), &mut |_| {})?;
        assert_eq!(ag.chunks_uploaded, 0);
        assert!(chunk_uploads(&recorder).is_empty());
        assert_eq!(store.get_trace_cursor(&path.to_string_lossy())?, None);
        assert_eq!(store.get_trace_cursor(&db.to_string_lossy())?, None);
    }
    Ok(())
}

fn incompressible_line(bytes: usize) -> String {
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut out = String::from("{\"noise\":\"");
    while out.len() < bytes {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        out.push_str(&format!("{state:016x}"));
    }
    out.push_str("\"}\n");
    out
}

// Covers: R-AGNT-23
#[test]
fn backfill_waits_by_throttle_and_live_uploads_do_not() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::TempDir::new()?;
    let path = dir.path().join("big.jsonl");
    std::fs::write(&path, incompressible_line(400_000))?;
    let other = dir.path().join("live.jsonl");
    std::fs::write(&other, incompressible_line(400_000))?;

    let mut store = LocalStore::open_in_memory()?;
    let recorder = Recorder::new(vec![Ok((200, POLICY_ALL))]);
    let mut hub = with_policy(&recorder, &mut store)?;
    let mut shipper = TraceShipper::new(Instant::now() + Duration::from_secs(3_600));

    let mut waits = Vec::new();
    shipper.ship_jsonl_file(
        &mut store,
        &mut hub,
        Tool::ClaudeCode,
        &path,
        BACKFILL,
        later(),
        &mut |d| waits.push(d),
    )?;
    assert_eq!(waits.len(), 1);
    assert!(waits[0] > Duration::from_millis(50), "{waits:?}");

    let mut live_waits = Vec::new();
    shipper.ship_jsonl_file(
        &mut store,
        &mut hub,
        Tool::ClaudeCode,
        &other,
        LIVE,
        later(),
        &mut |d| live_waits.push(d),
    )?;
    assert!(live_waits.is_empty());
    assert_eq!(chunk_uploads(&recorder).len(), 2);
    Ok(())
}
