use std::collections::BTreeSet;

use jiff::Timestamp;
use proptest::prelude::*;
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent, compute_event_id};
use tokonomi_core::trace::compute_source_hash;
use tokonomi_store::TokonomiStore;
use tokonomi_store::{SourceCursor, TraceCursor, effective_trace_cursor};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn make_event(native_key: &str, input: u64) -> Result<UsageEvent, Box<dyn std::error::Error>> {
    Ok(UsageEvent {
        provider: None,
        billing_observed_us: None,
        actual_spend_nanodollars: None,
        response_hash: None,
        event_id: compute_event_id(Tool::Codex, "s1", native_key),
        tool: Tool::Codex,
        model: "gpt-5".to_owned(),
        session_id: "s1".to_owned(),
        is_subagent: false,
        subagent_id: None,
        timestamp: Timestamp::from_second(1_765_000_000)?,
        tokens: TokenCounts {
            input_tokens: input,
            ..TokenCounts::default()
        },
        project: None,
        parent_session_id: None,
    })
}

fn trace_cursor(path: &str) -> TraceCursor {
    TraceCursor {
        source_path: path.to_owned(),
        file_id: Some("dev:1:ino:2".to_owned()),
        byte_offset: 4_096,
        last_row_idx: Some(7),
        last_meta_idx: Some(9),
        next_seq: 3,
        source_hash: compute_source_hash(Tool::ClaudeCode, path, Some("dev:1:ino:2"), 5),
    }
}

#[derive(Clone, Debug)]
enum Op {
    Upsert(u8, u64),
    Mark(Vec<u8>),
    Reset,
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        (0u8..6, 1u64..1_000).prop_map(|(k, t)| Op::Upsert(k, t)),
        proptest::collection::vec(0u8..6, 0..6).prop_map(Op::Mark),
        Just(Op::Reset),
    ]
}

// Covers: R-STOR-7
proptest! {
    #[test]
    fn sync_bookkeeping_never_deletes_events(ops in proptest::collection::vec(op(), 1..30)) {
        let fail = |e: Box<dyn std::error::Error>| TestCaseError::fail(e.to_string());
        let mut store = TokonomiStore::open_in_memory().map_err(|e| fail(e.into()))?;
        let mut seen = BTreeSet::new();
        for op in ops {
            match op {
                Op::Upsert(k, t) => {
                    let ev = make_event(&format!("k{k}"), t).map_err(fail)?;
                    store
                        .commit_local_scan_batch(&SourceCursor::default(), &[ev])
                        .map_err(|e| fail(e.into()))?;
                    seen.insert(k);
                }
                Op::Mark(keys) => {
                    let ids: Vec<String> = keys
                        .iter()
                        .map(|k| compute_event_id(Tool::Codex, "s1", &format!("k{k}")))
                        .collect();
                    store
                        .mark_local_events_synced(&ids, Timestamp::UNIX_EPOCH)
                        .map_err(|e| fail(e.into()))?;
                }
                Op::Reset => {
                    store.reset_local_sync_state().map_err(|e| fail(e.into()))?;
                }
            }
            prop_assert_eq!(
                store.list_usage_events(None).map_err(|e| fail(e.into()))?.len(),
                seen.len()
            );
        }
    }
}

// Covers: R-STOR-8
#[test]
fn trace_cursors_are_independent_of_source_cursors() -> TestResult {
    let mut store = TokonomiStore::open_in_memory()?;
    let path = "/logs/s.jsonl";
    assert_eq!(store.get_trace_cursor(path)?, None);
    let trace = trace_cursor(path);
    store.put_trace_cursor(&trace)?;
    assert_eq!(store.get_trace_cursor(path)?, Some(trace.clone()));
    assert_eq!(store.get_source_cursor(path)?, None);

    let reset_source = SourceCursor {
        source_path: path.to_owned(),
        file_id: Some("other".to_owned()),
        byte_offset: 0,
        last_row_idx: None,
        checkpoint_json: None,
    };
    store.commit_local_scan_batch(&reset_source, &[])?;
    assert_eq!(store.get_trace_cursor(path)?, Some(trace.clone()));

    let reset_trace = TraceCursor {
        byte_offset: 0,
        next_seq: 0,
        last_row_idx: None,
        last_meta_idx: None,
        ..trace
    };
    store.put_trace_cursor(&reset_trace)?;
    assert_eq!(store.get_trace_cursor(path)?, Some(reset_trace));
    assert_eq!(store.get_source_cursor(path)?, Some(reset_source));
    Ok(())
}

// Covers: R-STOR-9
#[test]
fn trace_cursor_rotates_source_hash_on_first_sight_truncation_or_replacement() {
    let path = "/logs/s.jsonl";
    let now = 1_765_000_000_000_000;
    let fresh = |file_id: Option<&str>| TraceCursor {
        source_path: path.to_owned(),
        file_id: file_id.map(str::to_owned),
        byte_offset: 0,
        last_row_idx: None,
        last_meta_idx: None,
        next_seq: 0,
        source_hash: compute_source_hash(Tool::ClaudeCode, path, file_id, now),
    };

    assert_eq!(
        effective_trace_cursor(Tool::ClaudeCode, path, None, Some("f1"), 10, now),
        fresh(Some("f1"))
    );

    let saved = trace_cursor(path);
    assert_eq!(
        effective_trace_cursor(
            Tool::ClaudeCode,
            path,
            Some(&saved),
            Some("dev:1:ino:2"),
            4_096,
            now
        ),
        saved
    );
    assert_eq!(
        effective_trace_cursor(
            Tool::ClaudeCode,
            path,
            Some(&saved),
            Some("dev:1:ino:2"),
            9_999,
            now
        ),
        saved
    );

    let truncated = effective_trace_cursor(
        Tool::ClaudeCode,
        path,
        Some(&saved),
        Some("dev:1:ino:2"),
        4_095,
        now,
    );
    assert_eq!(truncated, fresh(Some("dev:1:ino:2")));
    assert_ne!(truncated.source_hash, saved.source_hash);

    let replaced = effective_trace_cursor(
        Tool::ClaudeCode,
        path,
        Some(&saved),
        Some("dev:9:ino:9"),
        9_999,
        now,
    );
    assert_eq!(replaced, fresh(Some("dev:9:ino:9")));
}

// Covers: R-STOR-7 R-STOR-26 R-STOR-38
#[test]
fn local_and_remote_replay_preserve_explicit_charges_and_requeue_only_changes() -> TestResult {
    let mut store = TokonomiStore::open_in_memory()?;
    let local_id = store.local_machine_id()?;
    store.create_remote_machine("remote", "build", &[2; 32], 100)?;
    let blank = make_event("paid", 12)?;
    let paid = UsageEvent {
        provider: Some("anthropic".into()),
        actual_spend_nanodollars: Some(u64::MAX),
        response_hash: Some("hash".into()),
        ..blank.clone()
    };
    let free = UsageEvent {
        timestamp: Timestamp::from_second(blank.timestamp.as_second() + 1)?,
        actual_spend_nanodollars: Some(0),
        ..paid.clone()
    };
    let cursor = SourceCursor::default();
    let hub = tokonomi_store::hub::HubStore::from_store(store.clone());
    let sync_time = Timestamp::UNIX_EPOCH;
    let both = |store: &mut TokonomiStore, event: &UsageEvent| -> TestResult {
        let batch = std::slice::from_ref(event);
        store.commit_local_scan_batch(&cursor, batch)?;
        hub.ingest_events("remote", batch)?;
        Ok(())
    };
    both(&mut store, &blank)?;
    assert_eq!(
        store.acknowledge_local_events(std::slice::from_ref(&blank), sync_time)?,
        1
    );
    both(&mut store, &paid)?;
    assert_eq!(
        store.list_local_unsynced_events(5)?,
        std::slice::from_ref(&paid)
    );
    assert_eq!(
        store.acknowledge_local_events(std::slice::from_ref(&blank), sync_time)?,
        0
    );
    for id in [&local_id[..], "remote"] {
        assert_eq!(
            store.list_usage_events(Some(id))?,
            [(id.to_string(), paid.clone())]
        );
    }
    assert_eq!(
        store.acknowledge_local_events(std::slice::from_ref(&paid), sync_time)?,
        1
    );
    both(&mut store, &blank)?;
    both(&mut store, &paid)?;
    assert!(store.list_local_unsynced_events(5)?.is_empty());
    both(&mut store, &free)?;
    both(&mut store, &paid)?;
    both(&mut store, &blank)?;
    assert_eq!(
        store.list_local_unsynced_events(5)?,
        std::slice::from_ref(&free)
    );
    assert_eq!(
        hub.list_usage_events("remote")?,
        std::slice::from_ref(&free)
    );
    for id in [&local_id[..], "remote"] {
        assert_eq!(
            store.list_usage_events(Some(id))?,
            [(id.to_string(), free.clone())]
        );
    }
    Ok(())
}

// Covers: R-STOR-26 R-STOR-38
#[test]
fn sparse_charge_replay_uses_independent_field_times_across_restart_and_sync() -> TestResult {
    use tokonomi_core::model::merge_events;
    use tokonomi_store::hub::HubStore;

    let mut original = make_event("sparse", 10)?;
    original.provider = Some("anthropic".into());
    original.actual_spend_nanodollars = Some(10);
    let correction = UsageEvent {
        timestamp: Timestamp::from_second(original.timestamp.as_second() + 1)?,
        provider: Some("openai".into()),
        actual_spend_nanodollars: Some(20),
        ..original.clone()
    };
    let sparse = UsageEvent {
        timestamp: Timestamp::from_second(original.timestamp.as_second() + 2)?,
        ..make_event("sparse", 7)?
    };
    let check = |event: &UsageEvent| {
        assert_eq!(event.timestamp, sparse.timestamp);
        assert_eq!(event.tokens.input_tokens, 10);
        assert_eq!(event.actual_spend_nanodollars, Some(20));
        assert_eq!(event.provider.as_deref(), Some("openai"));
    };
    let events = [&original, &correction, &sparse];
    for [a, b, c] in [
        [0, 2, 1],
        [0, 1, 2],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let tmp = tempfile::tempdir()?;
        let db = tmp.path().join("tokonomi.sqlite");
        let cursor = SourceCursor::default();
        {
            let mut store = TokonomiStore::open(&db)?;
            store.create_remote_machine("remote", "worker", &[1; 32], 0)?;
            store.commit_local_scan_batch(&cursor, &[events[a].clone(), events[b].clone()])?;
        }
        let mut store = TokonomiStore::open(&db)?;
        let hub = HubStore::from_store(store.clone());
        let pending = store.list_local_unsynced_events(1)?;
        let synced: Vec<UsageEvent> = serde_json::from_slice(&serde_json::to_vec(&pending)?)?;
        hub.ingest_events("remote", &synced)?;
        let last = std::slice::from_ref(events[c]);
        store.commit_local_scan_batch(&cursor, last)?;
        hub.ingest_events("remote", last)?;
        check(&store.list_local_unsynced_events(1)?[0]);
        check(&hub.list_usage_events("remote")?[0]);
        check(&merge_events(
            &merge_events(events[a], events[b]),
            events[c],
        ));
        assert_eq!(store.list_usage_events(None)?.len(), 2);
    }

    let mut partial = sparse.clone();
    partial.provider = Some("custom".into());
    partial.actual_spend_nanodollars = Some(0);
    let mixed = merge_events(&merge_events(&original, &partial), &correction);
    assert_eq!(mixed.provider.as_deref(), Some("custom"));
    assert_eq!(mixed.actual_spend_nanodollars, Some(0));
    Ok(())
}

// Covers: R-STOR-40 R-PLAN-6
#[test]
fn incomplete_rollout_repair_leaves_readings_and_cursor_for_retry() -> TestResult {
    let mut store = TokonomiStore::open_in_memory()?;
    let mut cursor = SourceCursor {
        source_path: "rollout.jsonl".into(),
        ..Default::default()
    };
    store.commit_local_scan_batch(&cursor, &[make_event("seq:0", 10)?])?;
    let reading =
        tokonomi_store::PlanUsage::new(Tool::Codex, 300, 10, 100, 4200).ok_or("reading")?;
    cursor.byte_offset = 100;
    let repair = |events: &[UsageEvent], positions: &[Vec<String>]| {
        store.repair_rollouts(
            "s1",
            std::slice::from_ref(&cursor),
            events,
            positions,
            std::slice::from_ref(&reading),
        )
    };
    assert!(!repair(&[], &[])?);
    assert!(store.plan_usage(10)?.is_empty());
    assert_eq!(
        store
            .get_source_cursor(&cursor.source_path)?
            .ok_or("cursor")?
            .byte_offset,
        0
    );
    let recovered = make_event("recovered", 15)?;
    let positions = [vec![recovered.event_id.clone()]];
    assert!(repair(&[recovered], &positions)?);
    assert_eq!(store.plan_usage(10)?[0].0.used_bps, 4200);
    assert_eq!(store.get_source_cursor(&cursor.source_path)?, Some(cursor));
    assert_eq!(store.list_sessions(None)?[0].tokens.total(), 15);
    Ok(())
}
