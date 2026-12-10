use std::collections::BTreeSet;

use jiff::Timestamp;
use proptest::prelude::*;
use tempfile::TempDir;
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent, compute_event_id};
use tokonomi_core::trace::compute_source_hash;
use tokonomi_store::store::{
    LocalStore, QueryFilter, SourceCursor, TraceCursor, effective_trace_cursor,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const V1_SQL: &str = include_str!("../migrations/2026-12-09-000000_create_local_store/up.sql");

fn make_event(
    native_key: &str,
    input: u64,
    project: Option<&str>,
    parent: Option<&str>,
) -> Result<UsageEvent, Box<dyn std::error::Error>> {
    Ok(UsageEvent {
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
        project: project.map(str::to_owned),
        parent_session_id: parent.map(str::to_owned),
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

// Covers: R-STOR-1
#[test]
fn migrating_v1_database_adds_columns_and_trace_cursors_keeping_rows() -> TestResult {
    let dir = TempDir::new()?;
    let db = dir.path().join("tokonomi.sqlite");
    let old_id = compute_event_id(Tool::ClaudeCode, "old-session", "m1:r1");
    {
        let conn = rusqlite::Connection::open(&db)?;
        conn.execute_batch(V1_SQL)?;
        conn.execute_batch(
            "CREATE TABLE __diesel_schema_migrations (
                version VARCHAR(50) PRIMARY KEY NOT NULL,
                run_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
             );
             INSERT INTO __diesel_schema_migrations (version) VALUES ('20261209000000');",
        )?;
        conn.execute(
            "INSERT INTO usage_events VALUES (?1, 'claude_code', 'claude-opus-5-5', 'old-session',
             0, NULL, 1765000000000000, '2025-12-06', 10, 20, 0, 0, 0, 0, 1765000001)",
            [&old_id],
        )?;
    }

    let mut store = LocalStore::open(&db)?;
    let cols = store.table_columns("usage_events")?;
    assert!(cols.iter().any(|c| c == "project"));
    assert!(cols.iter().any(|c| c == "parent_session_id"));
    let trace_cols: BTreeSet<String> = store.table_columns("trace_cursors")?.into_iter().collect();
    let want: BTreeSet<String> = [
        "source_path",
        "file_id",
        "byte_offset",
        "last_row_idx",
        "last_meta_idx",
        "next_seq",
        "source_hash",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(trace_cols, want);

    let events = store.query_events(&QueryFilter::default())?;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].event_id, old_id);
    assert_eq!(events[0].tokens.output_tokens, 20);
    assert_eq!(events[0].project, None);
    assert_eq!(events[0].parent_session_id, None);

    store.upsert_event(&make_event("k2", 5, Some("/home/dev/p"), Some("parent-1"))?)?;
    let events = store.query_events(&QueryFilter::default())?;
    let new = events
        .iter()
        .find(|e| e.event_id == compute_event_id(Tool::Codex, "s1", "k2"))
        .ok_or("new event missing")?;
    assert_eq!(new.project.as_deref(), Some("/home/dev/p"));
    assert_eq!(new.parent_session_id.as_deref(), Some("parent-1"));
    Ok(())
}

// Covers: R-STOR-6
#[test]
fn reset_sync_state_requeues_every_event_without_touching_data_or_cursors() -> TestResult {
    let mut store = LocalStore::open_in_memory()?;
    let e1 = make_event("k1", 10, Some("/p"), None)?;
    let e2 = make_event("k2", 20, None, Some("parent"))?;
    let source = SourceCursor {
        source_path: "/logs/a.jsonl".to_owned(),
        file_id: Some("f".to_owned()),
        byte_offset: 123,
        last_row_idx: None,
        checkpoint_json: Some("{}".to_owned()),
    };
    store.commit_scan_batch(&[e1.clone(), e2.clone()], &source)?;
    let trace = trace_cursor("/logs/a.jsonl");
    store.put_trace_cursor(&trace)?;
    store.mark_synced(
        &[e1.event_id.clone(), e2.event_id.clone()],
        Timestamp::from_second(1_765_000_100)?,
    )?;
    assert!(store.fetch_unsent_batch(10)?.is_empty());
    let before = store.query_events(&QueryFilter::default())?;

    assert_eq!(store.reset_sync_state()?, 2);

    assert_eq!(store.fetch_unsent_batch(10)?.len(), 2);
    assert_eq!(store.query_events(&QueryFilter::default())?, before);
    assert_eq!(store.get_cursor("/logs/a.jsonl")?, Some(source));
    assert_eq!(store.get_trace_cursor("/logs/a.jsonl")?, Some(trace));
    Ok(())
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
        let mut store = LocalStore::open_in_memory().map_err(|e| fail(e.into()))?;
        let mut seen = BTreeSet::new();
        for op in ops {
            match op {
                Op::Upsert(k, t) => {
                    let ev = make_event(&format!("k{k}"), t, None, None).map_err(fail)?;
                    store.upsert_event(&ev).map_err(|e| fail(e.into()))?;
                    seen.insert(k);
                }
                Op::Mark(keys) => {
                    let ids: Vec<String> = keys
                        .iter()
                        .map(|k| compute_event_id(Tool::Codex, "s1", &format!("k{k}")))
                        .collect();
                    store
                        .mark_synced(&ids, Timestamp::UNIX_EPOCH)
                        .map_err(|e| fail(e.into()))?;
                }
                Op::Reset => {
                    store.reset_sync_state().map_err(|e| fail(e.into()))?;
                }
            }
            prop_assert_eq!(
                store.count_events().map_err(|e| fail(e.into()))?,
                u64::try_from(seen.len()).unwrap_or(u64::MAX)
            );
        }
    }
}

// Covers: R-STOR-8
#[test]
fn trace_cursors_are_independent_of_source_cursors() -> TestResult {
    let mut store = LocalStore::open_in_memory()?;
    let path = "/logs/s.jsonl";
    assert_eq!(store.get_trace_cursor(path)?, None);
    let trace = trace_cursor(path);
    store.put_trace_cursor(&trace)?;
    assert_eq!(store.get_trace_cursor(path)?, Some(trace.clone()));
    assert_eq!(store.get_cursor(path)?, None);

    let reset_source = SourceCursor {
        source_path: path.to_owned(),
        file_id: Some("other".to_owned()),
        byte_offset: 0,
        last_row_idx: None,
        checkpoint_json: None,
    };
    store.commit_scan_batch(&[], &reset_source)?;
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
    assert_eq!(store.get_cursor(path)?, Some(reset_source));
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
