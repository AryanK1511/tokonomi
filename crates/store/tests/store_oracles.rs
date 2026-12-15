use std::thread;

use jiff::Timestamp;
use proptest::prelude::*;
use tempfile::TempDir;
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent, compute_event_id};
use tokonomi_store::TokonomiStore;
use tokonomi_store::{QueryFilter, SourceCursor, SubagentFilter, effective_jsonl_cursor};

fn make_event(
    tool: Tool,
    model: &str,
    session_id: &str,
    native_key: &str,
    is_subagent: bool,
    ts_secs: i64,
    tokens: TokenCounts,
) -> Result<UsageEvent, Box<dyn std::error::Error>> {
    let ts = Timestamp::from_second(ts_secs)
        .ok()
        .ok_or("invalid timestamp")?;
    Ok(UsageEvent {
        provider: None,
        billing_observed_us: None,
        billing_method: None,
        plan: None,
        actual_spend_nanodollars: None,
        response_hash: None,
        event_id: compute_event_id(tool, session_id, native_key),
        tool,
        model: model.to_owned(),
        session_id: session_id.to_owned(),
        is_subagent,
        subagent_id: is_subagent.then(|| format!("sub-{session_id}")),
        project: None,
        parent_session_id: None,
        timestamp: ts,
        tokens,
    })
}

fn upsert(
    store: &mut TokonomiStore,
    event: &UsageEvent,
) -> Result<u64, Box<dyn std::error::Error>> {
    Ok(store.commit_local_scan_batch(&SourceCursor::default(), std::slice::from_ref(event))?)
}

fn count_events(store: &TokonomiStore) -> Result<usize, Box<dyn std::error::Error>> {
    Ok(store.list_usage_events(None)?.len())
}

fn table_columns(
    conn: &rusqlite::Connection,
    table: &str,
) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info(?1)")?;
    let names = stmt.query_map([table], |r| r.get::<_, String>(0))?;
    Ok(names.collect::<Result<_, _>>()?)
}

// Covers: R-ST-1 INV-6
#[test]
fn upsert_monotonic_max_and_resets_synced_at_only_when_tokens_increase()
-> Result<(), Box<dyn std::error::Error>> {
    let mut store = TokonomiStore::open_in_memory()?;

    let e1 = make_event(
        Tool::ClaudeCode,
        "claude-opus-5-5",
        "s1",
        "m1:r1",
        false,
        1_765_000_000,
        TokenCounts {
            input_tokens: 100,
            output_tokens: 50,
            ..TokenCounts::default()
        },
    )?;

    assert_eq!(upsert(&mut store, &e1)?, 1);

    let unsent = store.list_local_unsynced_events(10)?;
    assert_eq!(unsent.len(), 1);
    assert_eq!(unsent[0].event_id, e1.event_id);

    let synced_at = Timestamp::from_second(1_765_000_100)
        .ok()
        .ok_or("invalid ts")?;
    store.mark_local_events_synced(std::slice::from_ref(&e1.event_id), synced_at)?;
    assert!(store.list_local_unsynced_events(10)?.is_empty());

    let e_lower = make_event(
        Tool::ClaudeCode,
        "claude-opus-5-5",
        "s1",
        "m1:r1",
        false,
        1_764_999_000,
        TokenCounts {
            input_tokens: 10,
            output_tokens: 20,
            ..TokenCounts::default()
        },
    )?;
    assert_eq!(upsert(&mut store, &e_lower)?, 0);
    assert!(store.list_local_unsynced_events(10)?.is_empty());

    let e_higher = make_event(
        Tool::ClaudeCode,
        "claude-opus-5-5",
        "s1",
        "m1:r1",
        false,
        1_765_000_050,
        TokenCounts {
            input_tokens: 80,
            output_tokens: 120,
            ..TokenCounts::default()
        },
    )?;
    assert_eq!(upsert(&mut store, &e_higher)?, 0);

    let unsent_after = store.list_local_unsynced_events(10)?;
    assert_eq!(unsent_after.len(), 1);
    assert_eq!(unsent_after[0].tokens.input_tokens, 100);
    assert_eq!(unsent_after[0].tokens.output_tokens, 120);
    assert_eq!(unsent_after[0].timestamp.as_second(), 1_765_000_050);
    Ok(())
}

// Covers: R-ST-1 INV-5 INV-6
proptest! {
    #[test]
    fn store_upsert_idempotent_and_monotonic_proptest(
        in1 in 1u64..100_000,
        out1 in 1u64..100_000,
        in2 in 1u64..100_000,
        out2 in 1u64..100_000,
    ) {
        let Ok(mut store) = TokonomiStore::open_in_memory() else {
            prop_assert!(false, "failed to open in-memory store");
            return Ok(());
        };
        let Ok(e1) = make_event(
            Tool::Codex,
            "gpt-5",
            "sess-p",
            "turn-1",
            false,
            1_765_000_000,
            TokenCounts {
                input_tokens: in1,
                output_tokens: out1,
                ..TokenCounts::default()
            },
        ) else {
            return Ok(());
        };
        let Ok(e2) = make_event(
            Tool::Codex,
            "gpt-5",
            "sess-p",
            "turn-1",
            false,
            1_765_000_010,
            TokenCounts {
                input_tokens: in2,
                output_tokens: out2,
                ..TokenCounts::default()
            },
        ) else {
            return Ok(());
        };

        for ev in [&e1, &e1, &e2, &e2] {
            let _ = upsert(&mut store, ev);
        }

        let rows = store.query_local_events(&QueryFilter::default()).unwrap_or_default();
        prop_assert_eq!(rows.len(), 1);
        prop_assert_eq!(rows[0].tokens.input_tokens, in1.max(in2));
        prop_assert_eq!(rows[0].tokens.output_tokens, out1.max(out2));
    }
}

// Covers: R-ST-2
#[test]
fn commit_scan_batch_is_atomic_on_success_and_rollback() -> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let db_path = dir.path().join("tokonomi.sqlite");
    let mut store = TokonomiStore::open(&db_path)?;

    let e1 = make_event(
        Tool::ClaudeCode,
        "claude-opus-5-5",
        "s1",
        "k1",
        false,
        1_765_000_000,
        TokenCounts {
            input_tokens: 10,
            ..TokenCounts::default()
        },
    )?;
    let initial_cursor = SourceCursor {
        source_path: "/logs/claude/a.jsonl".to_owned(),
        file_id: Some("dev1:ino1".to_owned()),
        byte_offset: 128,
        last_row_idx: None,
        checkpoint_json: None,
    };
    store.commit_local_scan_batch(&initial_cursor, &[e1])?;
    assert_eq!(count_events(&store)?, 1);
    assert_eq!(
        store.get_source_cursor("/logs/claude/a.jsonl")?,
        Some(initial_cursor.clone())
    );

    let conn = rusqlite::Connection::open(&db_path)?;
    conn.execute_batch(
        "CREATE TRIGGER abort_poison BEFORE INSERT ON usage_events \
         WHEN NEW.event_id = 'poison-fault-id' \
         BEGIN SELECT RAISE(ABORT, 'injected fault'); END;",
    )?;

    let good_e2 = make_event(
        Tool::ClaudeCode,
        "claude-opus-5-5",
        "s1",
        "k2",
        false,
        1_765_000_010,
        TokenCounts {
            input_tokens: 20,
            ..TokenCounts::default()
        },
    )?;
    let mut poison_e3 = make_event(
        Tool::ClaudeCode,
        "claude-opus-5-5",
        "s1",
        "k3",
        false,
        1_765_000_020,
        TokenCounts {
            input_tokens: 30,
            ..TokenCounts::default()
        },
    )?;
    poison_e3.event_id = "poison-fault-id".to_owned();

    let next_cursor = SourceCursor {
        byte_offset: 512,
        ..initial_cursor.clone()
    };
    let res = store.commit_local_scan_batch(&next_cursor, &[good_e2, poison_e3]);
    assert!(res.is_err(), "expected fault trigger to abort batch");

    assert_eq!(count_events(&store)?, 1);
    assert_eq!(
        store.get_source_cursor("/logs/claude/a.jsonl")?,
        Some(initial_cursor)
    );
    Ok(())
}

// Covers: R-ST-3
#[test]
fn effective_jsonl_cursor_resets_on_truncation_or_file_id_change() {
    let saved = SourceCursor {
        source_path: "/logs/codex/r.jsonl".to_owned(),
        file_id: Some("1:100".to_owned()),
        byte_offset: 2048,
        last_row_idx: None,
        checkpoint_json: Some(r#"{"session_id":"s1"}"#.to_owned()),
    };

    let grown = effective_jsonl_cursor("/logs/codex/r.jsonl", Some(&saved), Some("1:100"), 4096);
    assert_eq!(grown.byte_offset, 2048);
    assert_eq!(grown.checkpoint_json, saved.checkpoint_json);

    let truncated = effective_jsonl_cursor("/logs/codex/r.jsonl", Some(&saved), Some("1:100"), 512);
    assert_eq!(truncated.byte_offset, 0);
    assert_eq!(truncated.checkpoint_json, None);

    let rotated = effective_jsonl_cursor("/logs/codex/r.jsonl", Some(&saved), Some("1:999"), 8192);
    assert_eq!(rotated.byte_offset, 0);
    assert_eq!(rotated.checkpoint_json, None);
    assert_eq!(rotated.file_id.as_deref(), Some("1:999"));
}

// Covers: R-ST-4
#[test]
fn store_uses_wal_busy_timeout_normal_sync_and_supports_concurrent_rw()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let db_path = dir.path().join("concurrent.sqlite");
    let store = TokonomiStore::open(&db_path)?;

    assert_eq!(store.journal_mode()?.to_ascii_lowercase(), "wal");
    assert!(store.busy_timeout_ms()? >= 5_000);
    const SQLITE_SYNC_NORMAL: i64 = 1;
    assert_eq!(store.synchronous_mode()?, SQLITE_SYNC_NORMAL);

    let writer_path = db_path.clone();
    let reader_path = db_path;

    let writer = thread::spawn(move || -> Result<(), String> {
        let mut s = TokonomiStore::open(&writer_path).map_err(|e| e.to_string())?;
        for i in 0..50i64 {
            let ev = make_event(
                Tool::ClaudeCode,
                "claude-opus-5-5",
                "s-conc",
                &format!("k-{i}"),
                false,
                1_765_000_000 + i,
                TokenCounts {
                    input_tokens: 10,
                    ..TokenCounts::default()
                },
            )
            .map_err(|e| e.to_string())?;
            s.commit_local_scan_batch(&SourceCursor::default(), &[ev])
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    });

    let reader = thread::spawn(move || -> Result<(), String> {
        let s = TokonomiStore::open(&reader_path).map_err(|e| e.to_string())?;
        for _ in 0..50 {
            let _ = s
                .query_local_events(&QueryFilter::default())
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    });

    writer.join().map_err(|_| "writer thread panicked")??;
    reader.join().map_err(|_| "reader thread panicked")??;
    assert_eq!(count_events(&store)?, 50);
    Ok(())
}

// Covers: R-ST-5 INV-3 INV-5
#[test]
fn query_filters_unsynced_order_and_schema_privacy() -> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let db_path = dir.path().join("queries.sqlite");
    let mut store = TokonomiStore::open(&db_path)?;

    let conn = rusqlite::Connection::open(&db_path)?;
    let mut stmt = conn.prepare(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
    )?;
    let tables: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<_, _>>()?;
    assert!(!tables.is_empty());
    let forbidden_cols = [
        "prompt",
        "content",
        "body",
        "message_text",
        "response_text",
        "source_code",
        "tool_args",
    ];
    for tbl in &tables {
        for col in table_columns(&conn, tbl)? {
            let lower = col.to_ascii_lowercase();
            assert!(
                !forbidden_cols.iter().any(|f| lower.contains(f)),
                "forbidden privacy column `{col}` in table `{tbl}`"
            );
        }
    }

    let e_day1_main = make_event(
        Tool::ClaudeCode,
        "claude-opus-5-5",
        "s1",
        "k1",
        false,
        1_796_724_000,
        TokenCounts {
            input_tokens: 100,
            output_tokens: 50,
            ..TokenCounts::default()
        },
    )?;
    let e_day2_sub = make_event(
        Tool::ClaudeCode,
        "claude-haiku-5-5",
        "s1",
        "k2",
        true,
        1_796_810_400,
        TokenCounts {
            input_tokens: 40,
            output_tokens: 20,
            ..TokenCounts::default()
        },
    )?;
    let e_day2_codex = make_event(
        Tool::Codex,
        "gpt-5.2-codex",
        "s2",
        "k3",
        false,
        1_796_810_500,
        TokenCounts {
            input_tokens: 300,
            output_tokens: 75,
            ..TokenCounts::default()
        },
    )?;

    for ev in [&e_day1_main, &e_day2_sub, &e_day2_codex] {
        upsert(&mut store, ev)?;
        upsert(&mut store, ev)?;
    }
    assert_eq!(count_events(&store)?, 3);

    let batch = store.list_local_unsynced_events(2)?;
    assert_eq!(batch.len(), 2);
    assert_eq!(batch[0].event_id, e_day1_main.event_id);
    assert_eq!(batch[1].event_id, e_day2_sub.event_id);

    store.mark_local_events_synced(
        std::slice::from_ref(&e_day1_main.event_id),
        Timestamp::from_second(1_796_900_000)?,
    )?;
    let remaining = store.list_local_unsynced_events(10)?;
    assert_eq!(remaining.len(), 2);
    assert_eq!(remaining[0].event_id, e_day2_sub.event_id);
    assert_eq!(remaining[1].event_id, e_day2_codex.event_id);

    let sub_only = store.query_local_events(&QueryFilter {
        subagents: SubagentFilter::Only,
        ..QueryFilter::default()
    })?;
    assert_eq!(sub_only.len(), 1);
    assert_eq!(sub_only[0].model, "claude-haiku-5-5");
    assert_eq!(sub_only[0].tokens.input_tokens, 40);

    let day2_start = Timestamp::from_second(1_796_800_000)
        .ok()
        .ok_or("invalid ts")?;
    let codex_day2 = store.query_local_events(&QueryFilter {
        since: Some(day2_start),
        tool: Some(Tool::Codex),
        ..QueryFilter::default()
    })?;
    assert_eq!(codex_day2.len(), 1);
    assert_eq!(codex_day2[0].tokens.input_tokens, 300);
    Ok(())
}

// Covers: R-ST-6
#[test]
fn query_events_filters_and_orders_deterministically_without_altering_tokens()
-> Result<(), Box<dyn std::error::Error>> {
    let mut store = TokonomiStore::open_in_memory()?;

    let e_late = make_event(
        Tool::ClaudeCode,
        "claude-sonnet-4-6",
        "s1",
        "k-late",
        false,
        1_796_810_500,
        TokenCounts {
            input_tokens: 250_000,
            output_tokens: 2_000,
            ..TokenCounts::default()
        },
    )?;
    let e_early_b = make_event(
        Tool::ClaudeCode,
        "claude-sonnet-4-6",
        "s1",
        "k-early-b",
        false,
        1_796_810_400,
        TokenCounts {
            input_tokens: 50_000,
            output_tokens: 1_000,
            ..TokenCounts::default()
        },
    )?;
    let e_early_a = make_event(
        Tool::ClaudeCode,
        "claude-sonnet-4-6",
        "s1",
        "k-early-a",
        true,
        1_796_810_400,
        TokenCounts {
            input_tokens: 10_000,
            output_tokens: 500,
            ..TokenCounts::default()
        },
    )?;
    let e_codex = make_event(
        Tool::Codex,
        "gpt-5.2-codex",
        "s2",
        "k-codex",
        false,
        1_796_810_450,
        TokenCounts {
            input_tokens: 15_000,
            cache_read_tokens: 5_000,
            ..TokenCounts::default()
        },
    )?;

    for ev in [&e_late, &e_early_b, &e_early_a, &e_codex] {
        upsert(&mut store, ev)?;
    }

    let all = store.query_local_events(&QueryFilter::default())?;
    assert_eq!(all.len(), 4);
    for pair in all.windows(2) {
        let ord = (pair[0].timestamp, &pair[0].event_id) <= (pair[1].timestamp, &pair[1].event_id);
        assert!(ord, "events must be ordered by (timestamp, event_id)");
    }

    let claude_main = store.query_local_events(&QueryFilter {
        tool: Some(Tool::ClaudeCode),
        model: Some("claude-sonnet-4-6".to_owned()),
        subagents: SubagentFilter::Exclude,
        ..QueryFilter::default()
    })?;
    assert_eq!(claude_main.len(), 2);
    assert_eq!(claude_main[0], e_early_b);
    assert_eq!(claude_main[1], e_late);
    Ok(())
}

// Covers: R-ST-6
proptest! {
    #[test]
    fn query_events_preserves_exact_tokens_and_order_proptest(
        ts_a in 1_700_000_000i64..1_800_000_000,
        ts_b in 1_700_000_000i64..1_800_000_000,
        in_a in 1u64..500_000,
        in_b in 1u64..500_000,
    ) {
        let mut store = TokonomiStore::open_in_memory()
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        let ev_a = make_event(
            Tool::ClaudeCode,
            "claude-sonnet-4-6",
            "s-prop",
            "a",
            false,
            ts_a,
            TokenCounts {
                input_tokens: in_a,
                ..TokenCounts::default()
            },
        ).map_err(|e| TestCaseError::fail(e.to_string()))?;
        let ev_b = make_event(
            Tool::ClaudeCode,
            "claude-sonnet-4-6",
            "s-prop",
            "b",
            false,
            ts_b,
            TokenCounts {
                input_tokens: in_b,
                ..TokenCounts::default()
            },
        ).map_err(|e| TestCaseError::fail(e.to_string()))?;

        store
            .commit_local_scan_batch(&SourceCursor::default(), &[ev_a.clone(), ev_b.clone()])
            .map_err(|e| TestCaseError::fail(e.to_string()))?;

        let rows = store
            .query_local_events(&QueryFilter::default())
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        prop_assert_eq!(rows.len(), 2);
        let mut expected = vec![ev_a, ev_b];
        expected.sort_by(|x, y| (x.timestamp, &x.event_id).cmp(&(y.timestamp, &y.event_id)));
        prop_assert_eq!(rows, expected);
    }
}
