mod common;

use std::time::{Duration, Instant};

use common::{POLICY_ALL, POLICY_CLAUDE_ONLY, Recorder, client};
use jiff::Timestamp;
use proptest::prelude::*;
use serde_json::Value;
use tokonomi_agent::syncer::{BackoffState, EventSyncer, JitterRng, SyncOutcome};
use tokonomi_core::config::SyncPolicy;
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent};
use tokonomi_store::SourceCursor;
use tokonomi_store::TokonomiStore;

struct FixedRng(u64);

impl JitterRng for FixedRng {
    fn next_u64(&mut self) -> u64 {
        self.0
    }
}

fn event(tool: Tool, seq: u64) -> UsageEvent {
    UsageEvent {
        provider: None,
        billing_observed_us: None,
        billing_method: None,
        plan: None,
        actual_spend_nanodollars: None,
        response_hash: None,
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
        project: Some("github.com/o/r".to_owned()),
        parent_session_id: None,
    }
}

fn store_with(events: &[UsageEvent]) -> Result<TokonomiStore, Box<dyn std::error::Error>> {
    let mut store = TokonomiStore::open_in_memory()?;
    store.commit_local_scan_batch(&SourceCursor::default(), events)?;
    Ok(store)
}

fn add(store: &mut TokonomiStore, event: &UsageEvent) -> Result<(), Box<dyn std::error::Error>> {
    store.commit_local_scan_batch(&SourceCursor::default(), std::slice::from_ref(event))?;
    Ok(())
}

fn drain(
    syncer: &mut EventSyncer,
    store: &mut TokonomiStore,
    hub: &mut tokonomi_agent::auth::HubClient,
    now: Instant,
    wall: Timestamp,
) -> Result<SyncOutcome, Box<dyn std::error::Error>> {
    Ok(syncer.drain_once(
        store,
        hub,
        &tokonomi_integrations::config::default_capture(),
        &SyncPolicy::default(),
        now,
        wall,
        &mut FixedRng(0),
    )?)
}

fn ingested(body: &[u8]) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
    let parsed: Value = serde_json::from_slice(body)?;
    Ok(parsed["events"].as_array().cloned().unwrap_or_default())
}

// Covers: R-AGNT-14
#[test]
fn heartbeat_precedes_ingest_and_policyless_heartbeat_fails()
-> Result<(), Box<dyn std::error::Error>> {
    let mut store = store_with(&[event(Tool::ClaudeCode, 1)])?;
    let now = Instant::now();

    let bare = Recorder::new(vec![Ok((200, "{}"))]);
    let mut hub = client(&bare)?;
    let outcome = drain(
        &mut EventSyncer::new(),
        &mut store,
        &mut hub,
        now,
        Timestamp::UNIX_EPOCH,
    )?;
    assert!(matches!(outcome, SyncOutcome::RetryScheduled { .. }));
    let requests = bare.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].url.ends_with("/api/v1/agent/heartbeat"));
    assert_eq!(requests[0].bearer.as_deref(), Some("tks_secret"));

    let ok = Recorder::new(vec![Ok((200, POLICY_ALL)), Ok((200, "{}"))]);
    let mut hub = client(&ok)?;
    drain(
        &mut EventSyncer::new(),
        &mut store,
        &mut hub,
        now,
        Timestamp::UNIX_EPOCH,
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
    let mut events: Vec<UsageEvent> = (0..620)
        .rev()
        .map(|seq| event(Tool::ClaudeCode, seq))
        .collect();
    events.push(event(Tool::Codex, 0));
    let mut store = store_with(&events)?;
    let recorder = Recorder::new(vec![
        Ok((200, POLICY_CLAUDE_ONLY)),
        Ok((200, "{}")),
        Ok((503, "")),
    ]);
    let mut hub = client(&recorder)?;
    let outcome = drain(
        &mut EventSyncer::new(),
        &mut store,
        &mut hub,
        Instant::now(),
        Timestamp::from_second(1_796_900_000)?,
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

    let unsent = store.list_local_unsynced_events(1_000)?;
    assert_eq!(unsent.len(), 121);
    assert!(unsent.iter().any(|e| e.tool == Tool::Codex));
    Ok(())
}

// Covers: R-AGNT-16
#[test]
fn failures_back_off_and_gate_until_delay_elapses() -> Result<(), Box<dyn std::error::Error>> {
    let mut store = store_with(&[event(Tool::ClaudeCode, 1)])?;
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

    let first = drain(&mut syncer, &mut store, &mut hub, t0, wall)?;
    assert!(
        matches!(first, SyncOutcome::RetryScheduled { delay, .. } if delay == Duration::from_secs(1))
    );
    let gated = drain(&mut syncer, &mut store, &mut hub, t0, wall)?;
    assert!(matches!(gated, SyncOutcome::BackedOff { .. }));
    assert_eq!(recorder.requests().len(), 2);

    let t1 = t0 + Duration::from_secs(1);
    let second = drain(&mut syncer, &mut store, &mut hub, t1, wall)?;
    assert!(
        matches!(second, SyncOutcome::RetryScheduled { delay, .. } if delay == Duration::from_millis(1_600))
    );
    assert_eq!(store.list_local_unsynced_events(10)?.len(), 1);

    let t2 = t1 + Duration::from_secs(2);
    let ok = drain(&mut syncer, &mut store, &mut hub, t2, wall)?;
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
    let mut store = store_with(&[event(Tool::ClaudeCode, 1)])?;
    let recorder = Recorder::new(vec![Ok((200, POLICY_ALL)), Ok((401, ""))]);
    let mut hub = client(&recorder)?;
    let mut syncer = EventSyncer::new();
    let now = Instant::now() + Duration::from_secs(3_600);
    for _ in 0..3 {
        let outcome = drain(
            &mut syncer,
            &mut store,
            &mut hub,
            now,
            Timestamp::UNIX_EPOCH,
        )?;
        assert_eq!(outcome, SyncOutcome::Revoked);
    }
    assert_eq!(recorder.requests().len(), 2);
    assert_eq!(store.list_local_unsynced_events(10)?.len(), 1);
    add(&mut store, &event(Tool::ClaudeCode, 2))?;
    assert_eq!(store.list_local_unsynced_events(10)?.len(), 2);
    Ok(())
}

// Covers: R-CFG-42, R-CFG-30
#[test]
fn legacy_hub_redaction_policy_cannot_authorize_ingest() -> Result<(), Box<dyn std::error::Error>> {
    let mut store = store_with(&[event(Tool::ClaudeCode, 1)])?;
    let recorder = Recorder::new(vec![Ok((
        200,
        r#"{"collection_policy":{"tools":["claude_code"],"traces":true,"redaction":{"enabled":false}}}"#,
    ))]);
    let mut hub = client(&recorder)?;
    let outcome = drain(
        &mut EventSyncer::new(),
        &mut store,
        &mut hub,
        Instant::now(),
        Timestamp::UNIX_EPOCH,
    )?;
    assert!(matches!(outcome, SyncOutcome::RetryScheduled { .. }));
    assert!(hub.policy().is_none());
    assert_eq!(recorder.requests().len(), 1);
    assert_eq!(store.list_local_unsynced_events(2)?.len(), 1);
    Ok(())
}

// Covers: R-PASS-6, R-AGNT-15
#[test]
fn policy_change_between_batches_leaves_excluded_events_pending_and_drains_allowed_ones()
-> Result<(), Box<dyn std::error::Error>> {
    let mut events: Vec<_> = (0..500).map(|i| event(Tool::ClaudeCode, i)).collect();
    let excluded = event(Tool::Codex, 500);
    let allowed = event(Tool::ClaudeCode, 501);
    events.extend([excluded.clone(), allowed.clone()]);
    let mut store = store_with(&events)?;
    let recorder = Recorder::new(vec![
        Ok((200, POLICY_ALL)),
        Ok((200, POLICY_CLAUDE_ONLY)),
        Ok((200, POLICY_CLAUDE_ONLY)),
    ]);
    drain(
        &mut EventSyncer::new(),
        &mut store,
        &mut client(&recorder)?,
        Instant::now(),
        Timestamp::UNIX_EPOCH,
    )?;
    let requests = recorder.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(ingested(&requests[1].body)?.len(), 500);
    let last = ingested(&requests[2].body)?;
    assert_eq!(last.len(), 1);
    assert_eq!(last[0]["event_id"], allowed.event_id);
    assert_eq!(store.list_local_unsynced_events(2)?, vec![excluded]);
    Ok(())
}
