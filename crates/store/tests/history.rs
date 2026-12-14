use tokonomi_core::model::Tool;
use tokonomi_store::{QueryFilter, TokonomiStore};

// Covers: R-HIST-1 R-HIST-2 R-LFT-1 INV-5
#[test]
fn opens_frozen_pre_registry_store_twice_without_rescan() -> Result<(), Box<dyn std::error::Error>>
{
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("tokonomi.sqlite");
    let old = rusqlite::Connection::open(&path)?;
    old.execute_batch(include_str!("fixtures/legacy.sql"))?;
    let expected: String =
        old.query_row("SELECT blob_key FROM trace_chunks", [], |row| row.get(0))?;
    drop(old);
    for _ in 0..2 {
        let store = TokonomiStore::open(&path)?;
        assert_eq!(store.local_machine_id()?, "m_legacy");
        let events = store.query_local_events(&QueryFilter::default())?;
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].tool, Tool::Codex);
        assert_eq!(events[0].event_id, "event");
        assert_eq!(events[0].tokens.total(), 21);
        assert!(events[0].provider.is_none() && events[0].response_hash.is_none());
        assert_eq!(store.list_sessions(None)?[0].tokens, events[0].tokens);
        let source = store.get_source_cursor("old.jsonl")?.ok_or("source")?;
        assert_eq!(source.byte_offset, 37);
        assert_eq!(
            source.checkpoint_json.as_deref(),
            Some(r#"{"session_id":"s"}"#)
        );
        let trace = store.get_trace_cursor("old.jsonl")?.ok_or("trace")?;
        assert_eq!((trace.byte_offset, trace.next_seq), (37, 1));
        let chunks = store.list_trace_chunks(None)?;
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].source_hash, trace.source_hash);
        assert_eq!(chunks[0].blob_key, expected);
        assert_eq!(chunks[0].synced_at_us, Some(1500000));
        assert!(store.list_local_unsynced_events(1)?.is_empty());
        assert!(store.list_local_unsynced_chunks(1)?.is_empty());
    }
    let conn = rusqlite::Connection::open(&path)?;
    conn.execute_batch(
        "UPDATE usage_events SET tool='retired';UPDATE sessions SET tool='retired';",
    )?;
    for _ in 0..2 {
        let store = TokonomiStore::open(&path)?;
        let all = store.query_local_events(&QueryFilter::default())?;
        assert_eq!(all.len(), 1);
        let tool = "retired".parse()?;
        assert_eq!(all[0].tool, tool);
        assert_eq!(
            all,
            store.query_local_events(&QueryFilter {
                tool: Some(tool),
                ..QueryFilter::default()
            })?
        );
        assert_eq!(store.list_sessions(None)?[0].tool, tool);
    }
    Ok(())
}
