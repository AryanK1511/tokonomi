mod common;

use common::{POLICY_ALL, Recorder, client};
use jiff::Timestamp;
use serde_json::{Value, json};
use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
    time::Instant,
};
use tempfile::TempDir;
use tokonomi_agent::{
    config::SourcesConfig,
    scanner::scan_into_store,
    syncer::{EventSyncer, JitterRng},
};
use tokonomi_core::{
    config::SyncPolicy,
    model::{Tool, UsageEvent, compute_event_id},
    trace::encode_chunk,
};
use tokonomi_integrations::{config::default_capture, history::snapshot_id};
use tokonomi_store::{QueryFilter, SourceCursor, TokonomiStore, TraceCursor};

type ResultTest<T = ()> = Result<T, Box<dyn Error>>;

fn response(second: u32, total: u64) -> String {
    let ts = format!("2026-03-01T12:00:{second:02}Z");
    let info = json!({"last_token_usage":{"input_tokens":10,"cached_input_tokens":4,"output_tokens":5,"total_tokens":15},
        "total_token_usage":{"input_tokens":total/3*2,"cached_input_tokens":total/15*4,"output_tokens":total/3,"total_tokens":total}});
    format!(
        "{}\n",
        json!({"timestamp":ts,"type":"event_msg","payload":{"type":"token_count","info":info}})
    )
}

fn log(records: &str) -> String {
    format!(
        "{}\n{}\n{records}",
        json!({"type":"session_meta","payload":{"id":"split","cwd":"/repo"}}),
        json!({"type":"turn_context","payload":{"model":"gpt-5"}})
    )
}

fn sources(root: &Path) -> SourcesConfig {
    SourcesConfig::from([(Tool::Codex, vec![root.to_owned()])])
}

fn archive(path: &Path, data: &str) -> ResultTest {
    fs::write(path, encode_chunk(data.as_bytes())?.compressed)?;
    Ok(())
}

// Covers: R-CX-8 R-INT-12 R-INT-13 R-INT-14 R-CX-5
#[test]
fn overlapping_segments_with_restarted_sequences_keep_distinct_equal_responses() -> ResultTest {
    for reverse in [true, false] {
        let tmp = TempDir::new()?;
        let root = tmp.path();
        let db = root.join("test.sqlite");
        let a = response(1, 15);
        let b = response(2, 30);
        let c = response(2, 45);
        let d = response(3, 45);
        let mut parts = [log(&format!("{a}{b}")), log(&format!("{b}{c}")), log(&d)];
        if reverse {
            parts.reverse();
        }
        for (idx, part) in parts.iter().enumerate() {
            archive(&root.join(format!("segment-{idx}.jsonl.zst")), part)?;
            let mut store = TokonomiStore::open(&db)?;
            scan_into_store(&mut store, &sources(root))?;
        }
        fs::write(root.join("copy.jsonl"), log(&format!("{a}{b}")))?;
        let mut store = TokonomiStore::open(&db)?;
        scan_into_store(&mut store, &sources(root))?;
        let rows = store.query_local_events(&QueryFilter::default())?;
        assert_eq!(
            rows.len(),
            4,
            "timestamps and cumulative totals are each insufficient alone"
        );
        assert!(rows.iter().all(|e| e.tokens.total() == 15));
        assert_eq!(store.list_sessions(None)?[0].tokens.total(), 60);
        assert_eq!(
            scan_into_store(&mut store, &sources(root))?.events_upserted,
            0
        );
    }
    Ok(())
}

struct Legacy {
    dir: TempDir,
    db: PathBuf,
    first: PathBuf,
    old: UsageEvent,
    trace: TraceCursor,
}
impl Legacy {
    fn new() -> ResultTest<Self> {
        let dir = TempDir::new()?;
        let db = dir.path().join("legacy.sqlite");
        let first = dir.path().join("a.jsonl.zst");
        let mut store = TokonomiStore::open(&db)?;
        // The old reader emitted seq:0 for the first response of both segments.
        let old: UsageEvent = serde_json::from_value(json!({
            "event_id":compute_event_id(Tool::Codex,"split","seq:0"),"session_id":"split","tool":"codex",
            "model":"gpt-5","timestamp":"2026-03-01T12:00:02Z","is_subagent":false,"project":"/repo",
            "tokens":{"input_tokens":6,"output_tokens":5,"thinking_tokens":0,"cache_read_tokens":4,"cache_write_5m_tokens":0,"cache_write_1h_tokens":0}
        }))?;
        for (path, second, total) in [(&first, 1, 15), (&dir.path().join("b.jsonl.zst"), 2, 30)] {
            let mut sample: serde_json::Value = serde_json::from_str(&response(second, total))?;
            sample["payload"]["rate_limits"] = json!({"limit_id":"codex","primary":{"window_minutes":300,"resets_at":1772367000, "used_percent":if second==1 {41.25}else{32.5}}});
            let data = log(&format!("{sample}\n"));
            archive(path, &data)?;
            let checkpoint = json!({"session_id":"split","active_model":"gpt-5","project":"/repo","is_subagent":false,
                "event_seq":1,"last_total":{"input_tokens":total/3*2,"cached_input_tokens":total/15*4,"cache_write_input_tokens":0,
                    "output_tokens":total/3,"reasoning_output_tokens":0,"total_tokens":total}});
            let cursor = SourceCursor {
                source_path: path.to_string_lossy().into_owned(),
                file_id: snapshot_id(path, &path.metadata()?)?,
                byte_offset: u64::try_from(data.len())?,
                checkpoint_json: Some(checkpoint.to_string()),
                last_row_idx: None,
            };
            store.commit_local_scan_batch(&cursor, std::slice::from_ref(&old))?;
        }
        store.mark_local_events_synced(std::slice::from_ref(&old.event_id), old.timestamp)?;
        let trace = TraceCursor {
            source_path: first.to_string_lossy().into_owned(),
            byte_offset: 40,
            next_seq: 2,
            source_hash: "a".repeat(64),
            ..Default::default()
        };
        store.put_trace_cursor(&trace)?;
        Ok(Self {
            dir,
            db,
            first,
            old,
            trace,
        })
    }

    fn scan(&self) -> ResultTest<tokonomi_agent::scanner::ScanStats> {
        Ok(scan_into_store(
            &mut TokonomiStore::open(&self.db)?,
            &sources(self.dir.path()),
        )?)
    }
}

// Covers: R-DISC-8 R-STOR-40 R-CX-8 R-PLAN-1 R-PLAN-6
#[test]
fn completed_archive_cursors_are_repaired_once_without_resetting_traces_or_identity() -> ResultTest
{
    let legacy = Legacy::new()?;
    let before = TokonomiStore::open(&legacy.db)?.local_machine_id()?;
    legacy.scan()?;
    let store = TokonomiStore::open(&legacy.db)?;
    assert_eq!(store.local_machine_id()?, before);
    assert_eq!(
        store.get_trace_cursor(&legacy.trace.source_path)?,
        Some(legacy.trace.clone())
    );
    let rows = store.query_local_events(&QueryFilter::default())?;
    assert_eq!(
        rows.iter()
            .map(|r| r.timestamp.to_string())
            .collect::<Vec<_>>(),
        ["2026-03-01T12:00:01Z", "2026-03-01T12:00:02Z"]
    );
    assert_eq!(store.list_sessions(None)?[0].tokens.total(), 30);
    for _ in 0..2 {
        let cycles = store.plan_usage(i64::MAX)?;
        assert_eq!(cycles.len(), 1);
        assert_eq!(cycles[0].0.used_bps, 3250);
        assert_eq!(cycles[0].1, 4125);
        assert_eq!(legacy.scan()?.events_upserted, 0);
    }
    assert_eq!(store.query_local_events(&QueryFilter::default())?, rows);
    Ok(())
}

// Covers: R-DISC-9 R-STOR-40 R-PLAN-6
#[test]
fn missing_archive_keeps_prior_usage_warns_and_retries_when_restored() -> ResultTest {
    let legacy = Legacy::new()?;
    let original = fs::read(&legacy.first)?;
    fs::remove_file(&legacy.first)?;
    let stats = legacy.scan()?;
    let store = TokonomiStore::open(&legacy.db)?;
    assert_eq!(
        store
            .query_local_events(&QueryFilter::default())?
            .iter()
            .map(|e| e.tokens.total())
            .sum::<u64>(),
        15
    );
    assert!(
        stats
            .warnings
            .iter()
            .any(|w| w.message.to_lowercase().contains("codex") && !w.message.contains("/repo"))
    );
    assert!(store.plan_usage(i64::MAX)?.is_empty());
    fs::write(&legacy.first, original)?;
    legacy.scan()?;
    assert_eq!(store.plan_usage(i64::MAX)?.len(), 1);
    assert_eq!(store.list_sessions(None)?[0].tokens.total(), 30);
    Ok(())
}

// Covers: R-STOR-40 R-DISC-8 R-PLAN-6
#[test]
fn failed_replacement_preserves_old_cursor_and_rollup_until_successful_retry() -> ResultTest {
    let legacy = Legacy::new()?;
    let store = TokonomiStore::open(&legacy.db)?;
    let path = legacy.first.to_string_lossy();
    let before = store.get_source_cursor(&path)?;
    let conn = rusqlite::Connection::open(&legacy.db)?;
    conn.execute_batch("CREATE TRIGGER reject_repair BEFORE INSERT ON usage_events BEGIN SELECT RAISE(ABORT,'interrupted'); END;")?;
    let _attempt = legacy.scan();
    assert!(store.plan_usage(i64::MAX)?.is_empty());
    assert_eq!(store.get_source_cursor(&path)?, before);
    assert_eq!(store.list_sessions(None)?[0].tokens.total(), 15);
    assert_eq!(
        store.query_local_events(&QueryFilter::default())?[0].event_id,
        legacy.old.event_id
    );
    conn.execute_batch("DROP TRIGGER reject_repair;")?;
    legacy.scan()?;
    assert_eq!(store.plan_usage(i64::MAX)?.len(), 1);
    assert_eq!(store.list_sessions(None)?[0].tokens.total(), 30);
    Ok(())
}

struct NoJitter;
impl JitterRng for NoJitter {
    fn next_u64(&mut self) -> u64 {
        0
    }
}

// Covers: R-SYNC-4 R-SYNC-1 R-STOR-40
#[test]
fn acknowledged_legacy_usage_queues_an_opaque_replacement_until_acknowledged() -> ResultTest {
    let legacy = Legacy::new()?;
    legacy.scan()?;
    let mut previous = None;
    for (pass, status) in [503, 200, 200].into_iter().enumerate() {
        let mut store = TokonomiStore::open(&legacy.db)?;
        let transport = Recorder::new(vec![Ok((200, POLICY_ALL)), Ok((status, "{}"))]);
        EventSyncer::new().drain_once(
            &mut store,
            &mut client(&transport)?,
            &default_capture(),
            &SyncPolicy::default(),
            Instant::now(),
            Timestamp::UNIX_EPOCH,
            &mut NoJitter,
        )?;
        let requests = transport.requests();
        let upload = requests.iter().find(|r| r.url.ends_with("/ingest"));
        if pass == 2 {
            assert!(store.list_local_unsynced_events(10)?.is_empty());
            assert!(upload.is_none(), "resent after acknowledgement");
            continue;
        }
        let payload: Value = serde_json::from_slice(&upload.ok_or("missing correction")?.body)?;
        let correction = &payload["corrections"][0];
        assert_eq!(correction["superseded_event_id"], legacy.old.event_id);
        let mut ids = payload["events"]
            .as_array()
            .ok_or("events")?
            .iter()
            .map(|e| e["event_id"].clone())
            .collect::<Vec<_>>();
        assert_eq!(ids.len(), 2);
        assert!(!ids.contains(&json!(legacy.old.event_id)));
        for id in correction["replacement_event_ids"]
            .as_array()
            .ok_or("replacement ids")?
        {
            ids.retain(|r| r != id);
        }
        assert!(ids.is_empty());
        assert!(!payload.to_string().contains("a.jsonl"));
        if let Some(prior) = previous.as_ref() {
            assert_eq!(prior, &payload);
        }
        previous = Some(payload);
    }
    Ok(())
}

// Covers: R-INT-14 R-CX-5
proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config {
        failure_persistence: None, ..Default::default()
    })]
    #[test]
    fn missing_cumulative_evidence_keeps_each_equal_position_on_resume(
        input in 1u64..1_000_000, prefix in 1usize..5, suffix in 1usize..5,
    ) {
        use tokonomi_integrations::parsers::codex::{CodexCheckpoint,parse_codex_bytes};
        let item=json!({"type":"event_msg","timestamp":"2026-03-01T10:00:01Z","payload":{
            "type":"token_count","info":{"last_token_usage":{"input_tokens":input}}}});
        let record=format!("{item}\n");
        let first=log(&record.repeat(prefix));
        let all=log(&record.repeat(prefix+suffix));
        let mut partial=parse_codex_bytes(first.as_bytes(),0,CodexCheckpoint::default());
        let tail=parse_codex_bytes(all.as_bytes(),partial.next_offset,partial.checkpoint);
        partial.events.extend(tail.events);
        let full=parse_codex_bytes(all.as_bytes(),0,CodexCheckpoint::default());
        proptest::prop_assert_eq!(&partial.events,&full.events);
        let ids=full.events.iter().map(|e|&e.event_id).collect::<std::collections::BTreeSet<_>>();
        proptest::prop_assert_eq!(ids.len(),prefix+suffix);
    }
}

// Covers: R-PLAN-7
#[test]
fn shared_windows_wait_for_capability_and_matching_acknowledgement() -> ResultTest {
    let dir = TempDir::new()?;
    let mut store = TokonomiStore::open(&dir.path().join("plans.sqlite"))?;
    store.select_profile(Tool::Codex, 3, 1, true)?;
    let row = tokonomi_store::PlanUsage::new(Tool::Codex, 300, 10, 50, 4250).ok_or("window")?;
    store.record_plan_usage(&[row])?;
    let advertised =
        r#"{"collection_policy":{"tools":["codex"]},"capabilities":{"plan_usage":true}}"#;
    let excluded = r#"{"collection_policy":{"tools":["codex"],"exclude_projects":["private"]},"capabilities":{"plan_usage":true}}"#;
    let ack = r#"{"collection_policy":{"tools":["codex"]},"plans_saved":1}"#;
    let wrong = r#"{"collection_policy":{"tools":["codex"]},"plans_saved":2}"#;
    for (policy, reply, send, remaining) in [
        (POLICY_ALL, ack, false, 1),
        (excluded, ack, false, 1),
        (advertised, POLICY_ALL, true, 1),
        (advertised, wrong, true, 1),
        (advertised, ack, true, 0),
    ] {
        let transport = Recorder::new(vec![Ok((200, policy)), Ok((200, reply))]);
        EventSyncer::new().drain_once(
            &mut store,
            &mut client(&transport)?,
            &default_capture(),
            &SyncPolicy::default(),
            Instant::now(),
            Timestamp::UNIX_EPOCH,
            &mut NoJitter,
        )?;
        let requests = transport.requests();
        let upload = requests.iter().find(|r| r.url.ends_with("/ingest"));
        assert_eq!(upload.is_some(), send);
        if let Some(request) = upload {
            let body: Value = serde_json::from_slice(&request.body)?;
            assert_eq!(body["plans"][0]["profile"], 3);
            assert_eq!(body["events"], json!([]));
            assert!(body["corrections"].as_array().is_none_or(Vec::is_empty));
        }
        assert_eq!(store.pending_plans(&[Tool::Codex])?.len(), remaining);
    }
    Ok(())
}
