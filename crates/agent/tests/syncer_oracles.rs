mod common;

use std::time::{Duration, Instant};

use common::{POLICY_ALL, POLICY_CLAUDE_ONLY, Recorder, client};
use jiff::Timestamp;
use proptest::prelude::*;
use serde_json::Value;
use tokonomi_agent::syncer::{BackoffState, EventSyncer, JitterRng, SyncOutcome};
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent};
use tokonomi_store::store::LocalStore;

struct FixedRng(u64);

impl JitterRng for FixedRng {
    fn next_u64(&mut self) -> u64 {
        self.0
    }
}

fn event(tool: Tool, seq: u64) -> UsageEvent {
    UsageEvent {
        event_id: format!("{}-{seq:05}", tool.as_str()),
        tool,
        model: "m".to_owned(),
        session_id: "s".to_owned(),
        is_subagent: false,
        subagent_id: None,
        timestamp: Timestamp::from_second(1_796_800_000 + i64::try_from(seq).unwrap_or(0))
            .unwrap_or(Timestamp::UNIX_EPOCH),
        tokens: TokenCounts {
            input_tokens: 1 + seq,
            ..TokenCounts::default()
        },
        project: Some("/raw/cwd".to_owned()),
        parent_session_id: None,
    }
}

fn ingested(body: &[u8]) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
    let parsed: Value = serde_json::from_slice(body)?;
    Ok(parsed["events"].as_array().cloned().unwrap_or_default())
}

// Covers: R-AGNT-14
#[test]
fn heartbeat_precedes_ingest_and_policyless_heartbeat_fails()
-> Result<(), Box<dyn std::error::Error>> {
    let mut store = LocalStore::open_in_memory()?;
    store.upsert_event(&event(Tool::ClaudeCode, 1))?;
    let now = Instant::now();

    let bare = Recorder::new(vec![Ok((200, "{}"))]);
    let mut hub = client(&bare)?;
    let outcome = EventSyncer::new().drain_once(
        &mut store,
        &mut hub,
        |_| None,
        now,
        Timestamp::UNIX_EPOCH,
        &mut FixedRng(0),
    )?;
    assert!(matches!(outcome, SyncOutcome::RetryScheduled { .. }));
    let requests = bare.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].url.ends_with("/api/v1/agent/heartbeat"));
    assert_eq!(requests[0].bearer.as_deref(), Some("tks_secret"));

    let ok = Recorder::new(vec![Ok((200, POLICY_ALL)), Ok((200, "{}"))]);
    let mut hub = client(&ok)?;
    EventSyncer::new().drain_once(
        &mut store,
        &mut hub,
        |_| None,
        now,
        Timestamp::UNIX_EPOCH,
        &mut FixedRng(0),
    )?;
    let urls: Vec<String> = ok.requests().into_iter().map(|r| r.url).collect();
    assert!(urls[0].ends_with("/api/v1/agent/heartbeat"));
    assert!(urls[1].ends_with("/api/v1/agent/ingest"));
    Ok(())
}

// Covers: R-AGNT-15
#[test]
fn batches_are_bounded_ordered_tool_filtered_attributed_and_marked_on_200()
-> Result<(), Box<dyn std::error::Error>> {
    let mut store = LocalStore::open_in_memory()?;
    for seq in (0..620).rev() {
        store.upsert_event(&event(Tool::ClaudeCode, seq))?;
    }
    store.upsert_event(&event(Tool::Codex, 0))?;
    let recorder = Recorder::new(vec![
        Ok((200, POLICY_CLAUDE_ONLY)),
        Ok((200, "{}")),
        Ok((503, "")),
    ]);
    let mut hub = client(&recorder)?;
    let outcome = EventSyncer::new().drain_once(
        &mut store,
        &mut hub,
        |_| Some("github.com/o/r".to_owned()),
        Instant::now(),
        Timestamp::from_second(1_796_900_000)?,
        &mut FixedRng(0),
    )?;
    assert!(matches!(outcome, SyncOutcome::RetryScheduled { .. }));

    let requests = recorder.requests();
    let first = ingested(&requests[1].body)?;
    let second = ingested(&requests[2].body)?;
    assert_eq!(first.len(), 500);
    assert_eq!(second.len(), 120);
    assert_eq!(first[0]["event_id"], "claude_code-00000");
    assert_eq!(first[499]["event_id"], "claude_code-00499");
    assert!(
        first
            .iter()
            .chain(&second)
            .all(|e| e["tool"] == "claude_code" && e["project"] == "github.com/o/r")
    );

    let unsent = store.fetch_unsent_batch(1_000)?;
    assert_eq!(unsent.len(), 121);
    assert!(unsent.iter().any(|e| e.tool == Tool::Codex));
    Ok(())
}

// Covers: R-AGNT-16
#[test]
fn failures_back_off_and_gate_until_delay_elapses() -> Result<(), Box<dyn std::error::Error>> {
    let mut store = LocalStore::open_in_memory()?;
    store.upsert_event(&event(Tool::ClaudeCode, 1))?;
    let recorder = Recorder::new(vec![
        Ok((200, POLICY_ALL)),
        Err("connection refused"),
        Ok((500, "")),
        Ok((200, "{}")),
    ]);
    let mut hub = client(&recorder)?;
    let mut syncer = EventSyncer::new();
    let t0 = Instant::now();
    let wall = Timestamp::UNIX_EPOCH;

    let first = syncer.drain_once(&mut store, &mut hub, |_| None, t0, wall, &mut FixedRng(0))?;
    assert!(
        matches!(first, SyncOutcome::RetryScheduled { delay, .. } if delay == Duration::from_secs(1))
    );
    let gated = syncer.drain_once(&mut store, &mut hub, |_| None, t0, wall, &mut FixedRng(0))?;
    assert!(matches!(gated, SyncOutcome::BackedOff { .. }));
    assert_eq!(recorder.requests().len(), 2);

    let t1 = t0 + Duration::from_secs(1);
    let second = syncer.drain_once(&mut store, &mut hub, |_| None, t1, wall, &mut FixedRng(0))?;
    assert!(
        matches!(second, SyncOutcome::RetryScheduled { delay, .. } if delay == Duration::from_millis(1_600))
    );
    assert_eq!(store.fetch_unsent_batch(10)?.len(), 1);

    let t2 = t1 + Duration::from_secs(2);
    let ok = syncer.drain_once(&mut store, &mut hub, |_| None, t2, wall, &mut FixedRng(0))?;
    assert!(matches!(ok, SyncOutcome::Synced { .. }));
    assert_eq!(syncer.backoff_failures(), 0);
    Ok(())
}

proptest! {
    // Covers: R-AGNT-16
    #[test]
    fn backoff_stays_within_jittered_doubling_bounds(seed in any::<u64>(), failures in 1u32..20) {
        let mut backoff = BackoffState::new();
        let mut rng = FixedRng(seed);
        for n in 0..failures {
            let delay = backoff.record_failure(&mut rng).as_millis();
            let base = (1_000u128 << n.min(6)).min(60_000);
            prop_assert!(delay >= (base * 80 / 100).max(1_000));
            prop_assert!(delay <= (base * 120 / 100).min(60_000));
        }
        backoff.reset();
        prop_assert_eq!(backoff.failures(), 0);
    }
}

// Covers: R-AGNT-17
#[test]
fn revoked_machine_stops_all_requests_and_keeps_events() -> Result<(), Box<dyn std::error::Error>> {
    let mut store = LocalStore::open_in_memory()?;
    store.upsert_event(&event(Tool::ClaudeCode, 1))?;
    let recorder = Recorder::new(vec![Ok((200, POLICY_ALL)), Ok((401, ""))]);
    let mut hub = client(&recorder)?;
    let mut syncer = EventSyncer::new();
    let now = Instant::now() + Duration::from_secs(3_600);
    for _ in 0..3 {
        let outcome = syncer.drain_once(
            &mut store,
            &mut hub,
            |_| None,
            now,
            Timestamp::UNIX_EPOCH,
            &mut FixedRng(0),
        )?;
        assert_eq!(outcome, SyncOutcome::Revoked);
    }
    assert_eq!(recorder.requests().len(), 2);
    assert_eq!(store.fetch_unsent_batch(10)?.len(), 1);
    store.upsert_event(&event(Tool::ClaudeCode, 2))?;
    assert_eq!(store.fetch_unsent_batch(10)?.len(), 2);
    Ok(())
}
