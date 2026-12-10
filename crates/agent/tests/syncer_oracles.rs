use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use proptest::prelude::*;
use tempfile::TempDir;
use tokonomi_agent::policy::{
    AgentState, CollectionPolicy, DEFAULT_BACKFILL_BYTES_PER_SEC, MAX_INGEST_BATCH_SIZE,
    load_agent_state, save_agent_state,
};
use tokonomi_agent::syncer::{BackoffState, EventSyncer, JitterRng, SyncOutcome};
use tokonomi_agent::transport::{HubResponse, HubTransport, INGEST_PATH, TransportError};
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent, compute_event_id};
use tokonomi_store::store::LocalStore;

struct FixedRng {
    next: u64,
}

impl JitterRng for FixedRng {
    fn next_u64(&mut self) -> u64 {
        let val = self.next;
        self.next = self.next.wrapping_mul(6364136223846793005).wrapping_add(1);
        val
    }
}

#[derive(Clone, Debug)]
struct RecordedJsonPost {
    url: String,
    bearer: Option<String>,
    body: serde_json::Value,
}

struct MockHubTransport {
    responses: Mutex<VecDeque<Result<HubResponse, TransportError>>>,
    posts: Mutex<Vec<RecordedJsonPost>>,
}

impl MockHubTransport {
    fn with_responses(resps: Vec<Result<HubResponse, TransportError>>) -> Self {
        Self {
            responses: Mutex::new(VecDeque::from(resps)),
            posts: Mutex::new(Vec::new()),
        }
    }

    fn posts(&self) -> Vec<RecordedJsonPost> {
        self.posts.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

impl HubTransport for MockHubTransport {
    fn post_json(
        &self,
        url: &str,
        bearer: Option<&str>,
        json_body: &[u8],
    ) -> Result<HubResponse, TransportError> {
        let parsed: serde_json::Value = serde_json::from_slice(json_body).unwrap_or_default();
        if let Ok(mut posts) = self.posts.lock() {
            posts.push(RecordedJsonPost {
                url: url.to_owned(),
                bearer: bearer.map(str::to_owned),
                body: parsed,
            });
        }
        self.responses
            .lock()
            .ok()
            .and_then(|mut q| q.pop_front())
            .unwrap_or_else(|| {
                Ok(HubResponse {
                    status: 200,
                    body: b"{}".to_vec(),
                })
            })
    }

    fn post_binary(
        &self,
        _url: &str,
        _bearer: Option<&str>,
        _content_type: &str,
        _headers: &[(&str, &str)],
        _body: &[u8],
    ) -> Result<HubResponse, TransportError> {
        Ok(HubResponse {
            status: 200,
            body: b"{}".to_vec(),
        })
    }
}

fn make_event(seq: u64, ts_sec: i64) -> UsageEvent {
    let key = format!("k-{seq:05}");
    UsageEvent {
        event_id: compute_event_id(Tool::ClaudeCode, "sess-sync", &key),
        tool: Tool::ClaudeCode,
        model: "claude-opus-5-5".to_owned(),
        session_id: "sess-sync".to_owned(),
        is_subagent: false,
        subagent_id: None,
        timestamp: Timestamp::from_second(ts_sec).unwrap_or(Timestamp::UNIX_EPOCH),
        tokens: TokenCounts {
            input_tokens: 100 + seq,
            output_tokens: 50,
            ..TokenCounts::default()
        },
    }
}

// Covers: R-AGNT-14
#[test]
fn syncer_drains_batches_up_to_500_ordered_and_marks_synced_only_on_200()
-> Result<(), Box<dyn std::error::Error>> {
    let mut store = LocalStore::open_in_memory()?;
    let total = 620u64;
    for i in 0..total {
        let ev = make_event(i, 1_796_800_000 + i64::try_from(i / 2).unwrap_or(0));
        store.upsert_event(&ev)?;
    }

    let transport = MockHubTransport::with_responses(vec![
        Ok(HubResponse {
            status: 200,
            body: b"{\"accepted\":500}".to_vec(),
        }),
        Ok(HubResponse {
            status: 200,
            body: b"{\"accepted\":120}".to_vec(),
        }),
    ]);

    let mut syncer = EventSyncer::new(
        "https://hub.tokonomi.sh".to_owned(),
        "m_test1".to_owned(),
        "tks_secret_abc".to_owned(),
        false,
        CollectionPolicy::default(),
    )?;
    let mut rng = FixedRng { next: 42 };
    let now_mono = Instant::now();
    let now_wall = Timestamp::from_second(1_796_900_000).unwrap_or(Timestamp::UNIX_EPOCH);

    let outcome = syncer.drain_once(
        &mut store,
        &transport,
        |_| Some("github.com/acme/repo".to_owned()),
        now_mono,
        now_wall,
        &mut rng,
    )?;

    assert_eq!(
        outcome,
        SyncOutcome::Synced {
            batches_sent: 2,
            events_synced: total,
            policy_updated: false,
        }
    );
    assert!(store.fetch_unsent_batch(10)?.is_empty());

    let posts = transport.posts();
    assert_eq!(posts.len(), 2);
    assert_eq!(
        posts[0].url,
        format!("https://hub.tokonomi.sh{INGEST_PATH}")
    );
    assert_eq!(posts[0].bearer.as_deref(), Some("tks_secret_abc"));

    let b0 = posts[0]
        .body
        .get("events")
        .and_then(serde_json::Value::as_array)
        .ok_or("missing events array")?;
    let b1 = posts[1]
        .body
        .get("events")
        .and_then(serde_json::Value::as_array)
        .ok_or("missing events array")?;
    assert_eq!(b0.len(), MAX_INGEST_BATCH_SIZE);
    assert_eq!(b1.len(), 120);

    // Verify strict (timestamp_us, event_id) ordering across both batches
    let mut prev_key: Option<(i64, String)> = None;
    for item in b0.iter().chain(b1.iter()) {
        let ts = item
            .get("timestamp_us")
            .and_then(serde_json::Value::as_i64)
            .ok_or("missing timestamp_us")?;
        let id = item
            .get("event_id")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing event_id")?
            .to_owned();
        assert_eq!(
            item.get("project").and_then(serde_json::Value::as_str),
            Some("github.com/acme/repo")
        );
        if let Some(ref prev) = prev_key {
            assert!((ts, id.clone()) >= *prev);
        }
        prev_key = Some((ts, id));
    }

    // Idle when nothing left unsynced
    let idle = syncer.drain_once(
        &mut store,
        &transport,
        |_| None,
        now_mono,
        now_wall,
        &mut rng,
    )?;
    assert_eq!(idle, SyncOutcome::Idle);
    assert_eq!(transport.posts().len(), 2);
    Ok(())
}

// Covers: R-AGNT-14, R-AGNT-15
#[test]
fn syncer_backs_off_1s_to_60s_with_jitter_on_offline_and_5xx_and_resets_on_200()
-> Result<(), Box<dyn std::error::Error>> {
    let mut store = LocalStore::open_in_memory()?;
    store.upsert_event(&make_event(1, 1_796_800_000))?;

    let transport = MockHubTransport::with_responses(vec![
        Err(TransportError::RequestFailed(
            "connection refused".to_owned(),
        )),
        Ok(HubResponse {
            status: 503,
            body: b"unavailable".to_vec(),
        }),
        Ok(HubResponse {
            status: 200,
            body: b"{}".to_vec(),
        }),
    ]);

    let mut syncer = EventSyncer::new(
        "https://hub.tokonomi.sh".to_owned(),
        "m_test1".to_owned(),
        "tks_secret_abc".to_owned(),
        false,
        CollectionPolicy::default(),
    )?;
    let mut rng = FixedRng { next: 7 };
    let t0 = Instant::now();
    let wall = Timestamp::from_second(1_796_900_000).unwrap_or(Timestamp::UNIX_EPOCH);

    let out1 = syncer.drain_once(&mut store, &transport, |_| None, t0, wall, &mut rng)?;
    let delay1 = match out1 {
        SyncOutcome::RetryScheduled { delay, status, .. } => {
            assert_eq!(status, None);
            assert!(delay >= Duration::from_secs(1) && delay <= Duration::from_secs(60));
            delay
        }
        other => return Err(format!("expected RetryScheduled, got {other:?}").into()),
    };
    assert_eq!(store.fetch_unsent_batch(10)?.len(), 1);
    assert_eq!(syncer.backoff_failures(), 1);

    // Calling before backoff expires must not hit transport
    let out_wait = syncer.drain_once(
        &mut store,
        &transport,
        |_| None,
        t0 + Duration::from_millis(500),
        wall,
        &mut rng,
    )?;
    assert!(matches!(out_wait, SyncOutcome::BackedOff { .. }));
    assert_eq!(transport.posts().len(), 1);

    // After delay1 expires -> 503 -> higher backoff, still unsynced
    let t1 = t0 + delay1;
    let out2 = syncer.drain_once(&mut store, &transport, |_| None, t1, wall, &mut rng)?;
    let delay2 = match out2 {
        SyncOutcome::RetryScheduled { delay, status, .. } => {
            assert_eq!(status, Some(503));
            assert!(delay >= Duration::from_secs(1) && delay <= Duration::from_secs(60));
            delay
        }
        other => return Err(format!("expected RetryScheduled, got {other:?}").into()),
    };
    assert_eq!(store.fetch_unsent_batch(10)?.len(), 1);
    assert_eq!(syncer.backoff_failures(), 2);

    // After delay2 expires -> 200 OK -> synced & backoff reset
    let t2 = t1 + delay2;
    let out3 = syncer.drain_once(&mut store, &transport, |_| None, t2, wall, &mut rng)?;
    assert_eq!(
        out3,
        SyncOutcome::Synced {
            batches_sent: 1,
            events_synced: 1,
            policy_updated: false,
        }
    );
    assert_eq!(syncer.backoff_failures(), 0);
    assert!(store.fetch_unsent_batch(10)?.is_empty());
    Ok(())
}

// Covers: R-AGNT-15
proptest! {
    #[test]
    fn backoff_always_bounded_between_1s_and_60s_and_resets(seed in any::<u64>(), steps in 1usize..20) {
        let mut backoff = BackoffState::new();
        let mut rng = FixedRng { next: seed };
        for _ in 0..steps {
            let d = backoff.record_failure(&mut rng);
            prop_assert!(d >= Duration::from_secs(1));
            prop_assert!(d <= Duration::from_secs(60));
        }
        backoff.reset();
        prop_assert_eq!(backoff.failures(), 0);
        let first_after_reset = backoff.record_failure(&mut rng);
        prop_assert!(first_after_reset >= Duration::from_secs(1));
        prop_assert!(first_after_reset <= Duration::from_millis(1_500));
    }
}

// Covers: R-AGNT-16
#[test]
fn syncer_stops_on_401_while_local_store_continues_recording_events()
-> Result<(), Box<dyn std::error::Error>> {
    let mut store = LocalStore::open_in_memory()?;
    store.upsert_event(&make_event(1, 1_796_800_000))?;

    let transport = MockHubTransport::with_responses(vec![Ok(HubResponse {
        status: 401,
        body: b"{\"error\":\"revoked\"}".to_vec(),
    })]);

    let mut syncer = EventSyncer::new(
        "https://hub.tokonomi.sh".to_owned(),
        "m_revoked".to_owned(),
        "tks_revoked_secret".to_owned(),
        false,
        CollectionPolicy::default(),
    )?;
    let mut rng = FixedRng { next: 1 };
    let t0 = Instant::now();
    let wall = Timestamp::from_second(1_796_900_000).unwrap_or(Timestamp::UNIX_EPOCH);

    let out1 = syncer.drain_once(&mut store, &transport, |_| None, t0, wall, &mut rng)?;
    assert_eq!(out1, SyncOutcome::Revoked);
    assert!(syncer.is_revoked());
    assert_eq!(store.fetch_unsent_batch(10)?.len(), 1);
    assert_eq!(transport.posts().len(), 1);

    // Local scanning still writes new events cleanly
    store.upsert_event(&make_event(2, 1_796_800_010))?;
    assert_eq!(store.count_events()?, 2);

    // Subsequent sync attempts do NOT issue any further HTTP requests
    let out2 = syncer.drain_once(
        &mut store,
        &transport,
        |_| None,
        t0 + Duration::from_secs(120),
        wall,
        &mut rng,
    )?;
    assert_eq!(out2, SyncOutcome::Revoked);
    assert_eq!(transport.posts().len(), 1);
    Ok(())
}

// Covers: R-AGNT-17, R-AGNT-18
#[test]
fn collection_policy_defaults_updates_from_hub_and_persists_across_restarts()
-> Result<(), Box<dyn std::error::Error>> {
    let default_policy = CollectionPolicy::default();
    assert!(default_policy.traces_enabled);
    assert_eq!(
        default_policy.backfill_rate_limit_bytes_per_sec,
        DEFAULT_BACKFILL_BYTES_PER_SEC
    );
    assert!(default_policy.extra_patterns.is_empty());

    let mut store = LocalStore::open_in_memory()?;
    store.upsert_event(&make_event(1, 1_796_800_000))?;

    let hub_reply = serde_json::json!({
        "accepted": 1,
        "collection_policy": {
            "traces_enabled": false,
            "extra_patterns": ["CORP_[0-9]{8}"],
            "backfill_rate_limit_bytes_per_sec": 524288,
            "max_batch_size": 250,
            "policy_version": "v2"
        }
    });
    let transport = MockHubTransport::with_responses(vec![Ok(HubResponse {
        status: 200,
        body: serde_json::to_vec(&hub_reply)?,
    })]);

    let mut syncer = EventSyncer::new(
        "https://hub.tokonomi.sh".to_owned(),
        "m_policy".to_owned(),
        "tks_policy_secret".to_owned(),
        false,
        CollectionPolicy::default(),
    )?;
    let mut rng = FixedRng { next: 3 };
    let out = syncer.drain_once(
        &mut store,
        &transport,
        |_| None,
        Instant::now(),
        Timestamp::from_second(1_796_900_000).unwrap_or(Timestamp::UNIX_EPOCH),
        &mut rng,
    )?;
    assert_eq!(
        out,
        SyncOutcome::Synced {
            batches_sent: 1,
            events_synced: 1,
            policy_updated: true,
        }
    );
    assert!(!syncer.policy().traces_enabled);
    assert_eq!(syncer.policy().extra_patterns, vec!["CORP_[0-9]{8}"]);
    assert_eq!(syncer.policy().backfill_rate_limit_bytes_per_sec, 524_288);
    assert_eq!(syncer.policy().max_batch_size, 250);

    // Persist and reload across restart
    let dir = TempDir::new()?;
    let state_path = dir.path().join("agent-state.json");
    let state = AgentState {
        collection_policy: syncer.policy().clone(),
        ..AgentState::default()
    };
    save_agent_state(&state_path, &state)?;
    let reloaded = load_agent_state(&state_path)?;
    assert_eq!(reloaded.collection_policy, *syncer.policy());
    Ok(())
}
