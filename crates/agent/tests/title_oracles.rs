mod common;

use common::{POLICY_ALL, Recorder, client};
use jiff::Timestamp;
use serde_json::{Value, json};
use std::time::Instant;
use tokonomi_agent::{
    auth::{AgentEndpoint, HubClient},
    trace_capturer::TraceCapturer,
    trace_syncer::TraceSyncer,
};
use tokonomi_core::{blob::LocalFsBlobStore, config::SyncPolicy, model::Tool, trace::TraceTitle};
use tokonomi_integrations::config::default_capture;
use tokonomi_store::TokonomiStore;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn capable() -> String {
    format!(
        r#"{{"capabilities":{{"session_titles":true}},{}"#,
        &POLICY_ALL[1..]
    )
}

fn seed(store: &mut TokonomiStore, blobs: &LocalFsBlobStore, dir: &std::path::Path) -> TestResult {
    let path = dir.join("s.jsonl");
    std::fs::write(
        &path,
        "{\"type\":\"user\",\"sessionId\":\"s\",\"message\":\"private prompt\"}\n",
    )?;
    TraceCapturer::new().capture_jsonl_file(
        store,
        blobs,
        &default_capture(),
        Tool::ClaudeCode,
        &path,
        None,
        Timestamp::now() + jiff::SignedDuration::from_hours(1),
    )?;
    rename(store, "First")
}

fn rename(store: &TokonomiStore, text: &str) -> TestResult {
    let chunks = store.list_trace_chunks(None)?;
    let chunk = chunks.first().ok_or("missing trace")?;
    store.record_title(
        &chunk.machine_id,
        chunk.tool,
        &chunk.source_hash,
        chunk.seq,
        TraceTitle::new(text, true).as_ref(),
    )?;
    Ok(())
}

fn drain(
    store: &mut TokonomiStore,
    blobs: &LocalFsBlobStore,
    hub: &mut HubClient,
    enabled: bool,
) -> TestResult {
    TraceSyncer::new(Instant::now()).drain_once(
        store,
        blobs,
        hub,
        &default_capture(),
        &SyncPolicy {
            traces: enabled,
            ..Default::default()
        },
        false,
        Timestamp::now(),
        &mut |_| {},
    )?;
    Ok(())
}

// Covers: R-TITLE-3 R-TITLE-4 R-TITLE-8
#[test]
fn old_hub_acknowledges_bytes_then_upgrade_recovers_title_across_restart() -> TestResult {
    let dir = tempfile::tempdir()?;
    let blobs = LocalFsBlobStore::new(dir.path());
    let db = dir.path().join("agent.sqlite");
    let mut store = TokonomiStore::open(&db)?;
    seed(&mut store, &blobs, dir.path())?;
    let old = Recorder::new(vec![Ok((200, POLICY_ALL)), Ok((200, POLICY_ALL))]);
    let mut hub = client(&old)?;
    hub.post(AgentEndpoint::Heartbeat, "{}")?;
    drain(&mut store, &blobs, &mut hub, true)?;
    let sent = old.requests();
    assert_eq!(sent.len(), 2);
    assert!(sent[1].url.ends_with("/traces/chunks"));
    assert!(
        sent[1]
            .headers
            .iter()
            .all(|(k, _)| !k.eq_ignore_ascii_case("X-Tokonomi-Trace-Title"))
    );
    assert!(store.list_local_unsynced_chunks(1)?.is_empty());
    drop(store);

    let mut store = TokonomiStore::open(&db)?;
    let new = Recorder::new(vec![
        Ok((200, POLICY_ALL)),
        Ok((200, &capable())),
        Ok((200, r#"{"acknowledged_revision":1}"#)),
    ]);
    let mut hub = client(&new)?;
    hub.post(AgentEndpoint::Heartbeat, "{}")?;
    drain(&mut store, &blobs, &mut hub, true)?;
    assert_eq!(new.requests().len(), 1);
    hub.post(AgentEndpoint::Heartbeat, "{}")?;
    drain(&mut store, &blobs, &mut hub, false)?;
    assert_eq!(new.requests().len(), 2);
    drain(&mut store, &blobs, &mut hub, true)?;
    drain(&mut store, &blobs, &mut hub, true)?;
    let requests = new.requests();
    assert_eq!(requests.len(), 3);
    let update = &requests[2];
    assert!(update.url.ends_with("/api/v1/agent/traces/titles"));
    assert_eq!(update.bearer.as_deref(), Some("tks_secret"));
    let body: Value = serde_json::from_slice(&update.body)?;
    assert_eq!(body["title"], "First");
    assert_eq!(body["revision"], 1);
    assert!(!body.to_string().contains("private prompt"));
    Ok(())
}

// Covers: R-TITLE-4 R-TITLE-5 R-TITLE-8
#[test]
fn rename_never_requeues_bytes_and_only_matching_ack_retires_title() -> TestResult {
    let dir = tempfile::tempdir()?;
    let blobs = LocalFsBlobStore::new(dir.path());
    let mut store = TokonomiStore::open_in_memory()?;
    seed(&mut store, &blobs, dir.path())?;
    let c = store.list_local_unsynced_chunks(1)?.pop().ok_or("chunk")?;
    store.mark_local_chunk_synced(c.tool, &c.source_hash, c.seq, 1)?;
    rename(&store, "Second")?;
    assert!(store.list_local_unsynced_chunks(1)?.is_empty());
    let replies = Recorder::new(vec![
        Ok((200, &capable())),
        Ok((200, "{}")),
        Ok((200, r#"{"acknowledged_revision":1}"#)),
        Ok((200, r#"{"acknowledged_revision":2}"#)),
    ]);
    let mut hub = client(&replies)?;
    hub.post(AgentEndpoint::Heartbeat, "{}")?;
    for expected in [2, 3, 4, 4] {
        drain(&mut store, &blobs, &mut hub, true)?;
        assert_eq!(replies.requests().len(), expected);
    }
    for request in replies.requests().iter().skip(1) {
        assert!(request.url.ends_with("/traces/titles"));
        let body: Value = serde_json::from_slice(&request.body)?;
        assert_eq!(body["revision"], 2);
        assert_eq!(body["title"], "Second");
    }
    Ok(())
}

// Covers: R-TITLE-1 R-TITLE-2
#[test]
fn explicit_custom_removal_reveals_generated_name_and_malformed_data_does_not() {
    let generated = json!({"type":"ai-title","sessionId":"s","aiTitle":"Generated"});
    let custom = json!({"type":"custom-title","sessionId":"s","customTitle":"Custom"});
    let clear = json!({"type":"custom-title","sessionId":"s","customTitle":""});
    let raw = format!("{generated}\n{custom}\n");
    assert_eq!(
        TraceTitle::from_claude(format!("{raw}{{").as_bytes(), "s"),
        TraceTitle::new("Custom", true)
    );
    assert_eq!(
        TraceTitle::from_claude(format!("{raw}{clear}\n").as_bytes(), "s"),
        TraceTitle::new("Generated", false)
    );
}

// Covers: R-TITLE-3 R-TITLE-4 R-TITLE-5 R-TITLE-8
#[test]
fn pending_title_obeys_capture_and_missing_remote_chunk_ends_retries() -> TestResult {
    let dir = tempfile::tempdir()?;
    let blobs = LocalFsBlobStore::new(dir.path());
    let mut store = TokonomiStore::open_in_memory()?;
    seed(&mut store, &blobs, dir.path())?;
    let c = store.list_local_unsynced_chunks(1)?.pop().ok_or("chunk")?;
    store.mark_local_chunk_synced(c.tool, &c.source_hash, c.seq, 1)?;
    let replies = Recorder::new(vec![
        Ok((200, &capable())),
        Ok((200, r#"{"missing_chunk":true}"#)),
    ]);
    let mut hub = client(&replies)?;
    hub.post(AgentEndpoint::Heartbeat, "{}")?;
    let mut capture = default_capture();
    capture.traces = false;
    TraceSyncer::new(Instant::now()).drain_once(
        &mut store,
        &blobs,
        &mut hub,
        &capture,
        &SyncPolicy::default(),
        false,
        Timestamp::now(),
        &mut |_| {},
    )?;
    assert_eq!(replies.requests().len(), 1);
    drain(&mut store, &blobs, &mut hub, true)?;
    let sent = replies.requests();
    assert_eq!(sent.len(), 2);
    assert!(sent[1].url.ends_with("/traces/titles"));
    drain(&mut store, &blobs, &mut hub, true)?;
    assert_eq!(replies.requests().len(), 2);
    assert!(store.list_local_unsynced_chunks(1)?.is_empty());
    assert_eq!(store.chunk_title(&c)?, TraceTitle::new("First", true));
    Ok(())
}
