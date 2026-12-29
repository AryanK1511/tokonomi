use std::{
    fs,
    path::Path,
    time::{Duration, SystemTime},
};
use tempfile::TempDir;
use tokonomi_agent::{
    config::{SourcesConfig, resolve_sources},
    scanner::{Collector, ScanPlan, scan_into_store, scan_sources_with},
};
use tokonomi_core::{
    blob::{ChunkBlobStore, LocalFsBlobStore},
    model::Tool,
    trace::{decode_chunk, encode_chunk},
};
use tokonomi_integrations::config::{SourcesSection, default_capture};
use tokonomi_store::{QueryFilter, TokonomiStore};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn rollout(session: &str, date: &str) -> String {
    format!(
        r#"{{"type":"session_meta","payload":{{"id":"{session}","cwd":"/work/repo"}}}}
{{"type":"turn_context","payload":{{"model":"gpt-5"}}}}
{{"type":"event_msg","timestamp":"{date}T12:00:00Z","payload":{{"type":"token_count","info":{{"last_token_usage":{{"input_tokens":10,"cached_input_tokens":4,"output_tokens":5,"reasoning_output_tokens":2,"total_tokens":15}}}}}}}}
"#
    )
}

fn historical(path: &Path, bytes: &[u8], seconds: u64) -> std::io::Result<()> {
    fs::write(path, bytes)?;
    fs::File::open(path)?.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
}

fn compressed(path: &Path, text: &str) -> std::io::Result<()> {
    historical(path, &encode_chunk(text.as_bytes())?.compressed, 100)
}

// Covers: R-INT-10 R-INT-12 R-CX-7 R-DISC-1 R-DISC-7
#[test]
fn upgrade_backfills_distinct_annual_and_thirty_day_totals_without_reset() -> TestResult {
    let home = TempDir::new()?;
    let active = home.path().join(".codex/sessions");
    let archive = home.path().join(".codex/archived_sessions");
    fs::create_dir_all(&active)?;
    fs::create_dir_all(&archive)?;
    let db = home.path().join("tokonomi.sqlite");
    let current = rollout("current", "2026-12-09");
    fs::write(active.join("live.jsonl"), &current)?;
    let totals = |store: &TokonomiStore, since: &str| -> Result<u64, Box<dyn std::error::Error>> {
        let events = store.query_local_events(&QueryFilter {
            since: Some(since.parse()?),
            until: Some("2026-12-15T05:00:00Z".parse()?),
            ..Default::default()
        })?;
        Ok(events.iter().map(|e| e.tokens.total()).sum())
    };
    let sources = resolve_sources(&SourcesSection::default(), home.path());
    {
        let mut store = TokonomiStore::open(&db)?;
        scan_into_store(&mut store, &sources)?;
        assert_eq!(totals(&store, "2026-01-01T05:00:00Z")?, 15);
    }
    compressed(
        &active.join("recent.jsonl.zst"),
        &rollout("recent", "2026-11-23"),
    )?;
    compressed(&active.join("old.jsonl.zst"), &rollout("old", "2026-03-01"))?;
    compressed(&archive.join("copy.jsonl.zst"), &current)?;
    fs::write(archive.join("older.jsonl"), rollout("older", "2026-01-02"))?;
    compressed(
        &archive.join("last-year.jsonl.zst"),
        &rollout("prior", "2025-12-31"),
    )?;
    for pass in 0..2 {
        let mut store = TokonomiStore::open(&db)?;
        let stats = scan_into_store(&mut store, &sources)?;
        assert_eq!(totals(&store, "2026-11-15T05:00:00Z")?, 30);
        assert_eq!(totals(&store, "2026-01-01T05:00:00Z")?, 60);
        assert_eq!(totals(&store, "2025-01-01T05:00:00Z")?, 75);
        if pass == 1 {
            assert_eq!(stats.events_upserted, 0);
        }
    }
    Ok(())
}

// Covers: R-CX-7 R-INT-12
#[test]
fn overlapping_plain_and_compressed_rollouts_preserve_each_response_once() -> TestResult {
    let dir = TempDir::new()?;
    let root = dir.path();
    let first = rollout("same", "2026-01-02");
    let second = rollout("same", "2026-01-03");
    let full = format!("{}{}\n", first, second.lines().last().ok_or("no event")?);
    let sources = SourcesConfig::from([(Tool::Codex, vec![root.to_owned()])]);
    let mut store = TokonomiStore::open_in_memory()?;
    fs::write(root.join("live.jsonl"), &first)?;
    scan_into_store(&mut store, &sources)?;
    compressed(&root.join("longer.jsonl.zst"), &full)?;
    scan_into_store(&mut store, &sources)?;
    let events = store.query_local_events(&QueryFilter::default())?;
    assert_eq!(events.len(), 2);
    assert_ne!(events[0].event_id, events[1].event_id);
    assert_eq!(events[0].tokens, events[1].tokens);
    assert_eq!(events[1].tokens.total(), 15);
    Ok(())
}

// Covers: R-DISC-2 R-DISC-7
#[test]
fn incomplete_archive_is_retried_without_losing_a_sibling_or_advancing_its_cursor() -> TestResult {
    let dir = TempDir::new()?;
    let path = dir.path().join("a.jsonl.zst");
    let sources = SourcesConfig::from([(Tool::Codex, vec![dir.path().to_owned()])]);
    let mut store = TokonomiStore::open_in_memory()?;
    compressed(&path, &rollout("original", "2026-01-02"))?;
    scan_into_store(&mut store, &sources)?;
    let before = store
        .get_source_cursor(&path.to_string_lossy())?
        .ok_or("no committed cursor")?;
    let bytes = encode_chunk(rollout("repaired", "2026-01-03").as_bytes())?.compressed;
    fs::write(&path, &bytes[..bytes.len() / 2])?;
    historical(
        &dir.path().join("b.jsonl"),
        rollout("sibling", "2026-01-04").as_bytes(),
        1,
    )?;
    let scan = scan_into_store(&mut store, &sources)?;
    assert!(!scan.warnings.is_empty());
    assert_eq!(
        store.get_source_cursor(&path.to_string_lossy())?,
        Some(before)
    );
    assert_eq!(store.query_local_events(&QueryFilter::default())?.len(), 2);
    fs::write(&path, bytes)?;
    assert!(scan_into_store(&mut store, &sources)?.warnings.is_empty());
    assert_eq!(store.query_local_events(&QueryFilter::default())?.len(), 3);
    Ok(())
}

// Covers: R-DISC-5
#[test]
fn both_passes_start_with_newest_files_across_tools_and_break_ties_by_id_and_path() -> TestResult {
    let dir = TempDir::new()?;
    let claude = dir.path().join("claude");
    let codex = dir.path().join("codex");
    fs::create_dir_all(&claude)?;
    fs::create_dir_all(&codex)?;
    let sources = SourcesConfig::from([
        (Tool::Codex, vec![codex.clone()]),
        (Tool::ClaudeCode, vec![claude.clone()]),
    ]);
    for (name, time) in [("oldest", 1), ("b", 2), ("a", 2), ("newest", 3)] {
        historical(
            &codex.join(format!("{name}.jsonl")),
            rollout(name, "2026-01-02").as_bytes(),
            time,
        )?;
    }
    historical(&claude.join("middle.jsonl"),b"{\"type\":\"assistant\",\"sessionId\":\"middle\",\"cwd\":\"/work/repo\",\"requestId\":\"r\",\"timestamp\":\"2026-02-01T00:00:00Z\",\"message\":{\"id\":\"m\",\"model\":\"claude-opus-4\",\"usage\":{\"input_tokens\":1,\"output_tokens\":2}}}\n",2)?;
    let mut store = TokonomiStore::open_in_memory()?;
    let mut seen = vec![];
    scan_sources_with(&mut store, &sources, &mut |e| {
        seen.push(e.session_id.clone())
    })?;
    assert_eq!(seen, ["newest", "middle", "a", "b", "oldest"]);
    let mut done = vec![];
    ScanPlan::collect(&sources, None).capture(
        &mut Collector::new(&store)?,
        &mut store,
        &LocalFsBlobStore::new(dir.path()),
        &default_capture(),
        &|_, _, _| true,
        &mut |t| done.push(t),
    );
    assert_eq!(
        done,
        [
            Tool::Codex,
            Tool::ClaudeCode,
            Tool::Codex,
            Tool::Codex,
            Tool::Codex
        ]
    );
    Ok(())
}

// Covers: R-PASS-8 R-INT-12 R-LFT-19
#[test]
fn moved_compressed_trace_preserves_repeated_turns_without_resurrecting_expired_history()
-> TestResult {
    let dir = TempDir::new()?;
    let root = dir.path();
    let blobs = LocalFsBlobStore::new(root);
    let sources = SourcesConfig::from([(Tool::Codex, vec![root.to_owned()])]);
    let mut store = TokonomiStore::open_in_memory()?;
    let pass = |store: &mut TokonomiStore| -> TestResult {
        Collector::new(store)?.scan_and_capture(
            store,
            &sources,
            None,
            &blobs,
            &default_capture(),
        )?;
        Ok(())
    };
    let turn = "{\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":[{\"type\":\"input_text\",\"text\":\"repeat\"}]}}\n";
    let text = format!("{}{turn}{turn}", rollout("thread", "2026-02-04"));
    let path = root.join("rollout.jsonl.zst");
    compressed(&path, &text)?;
    pass(&mut store)?;
    let chunks = store.list_trace_chunks(None)?;
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0].session_id, "thread");
    assert_eq!(
        decode_chunk(&blobs.get(&chunks[0].blob_key)?.ok_or("blob missing")?)?,
        text.as_bytes()
    );
    fs::create_dir(root.join("archived_sessions"))?;
    fs::rename(&path, root.join("archived_sessions/moved.jsonl.zst"))?;
    historical(&root.join("copy.jsonl"), text.as_bytes(), 2)?;
    pass(&mut store)?;
    assert_eq!(store.list_trace_chunks(None)?.len(), 1);
    store.purge_expired_local_traces(&blobs, i64::MAX)?;
    compressed(&root.join("another.jsonl.zst"), &text)?;
    pass(&mut store)?;
    assert!(store.list_trace_chunks(None)?.is_empty());
    assert_eq!(store.query_local_events(&QueryFilter::default())?.len(), 1);
    Ok(())
}

// Covers: R-PASS-8 R-LFT-13 R-INT-12
#[test]
fn a_longer_archive_after_deletion_only_captures_new_lines_when_allowed() -> TestResult {
    use tokonomi_store::hub::{HubStore, TraceDeletion};
    let dir = TempDir::new()?;
    let root = dir.path();
    let sources = SourcesConfig::from([(Tool::Codex, vec![root.to_owned()])]);
    let blobs = LocalFsBlobStore::new(root);
    let mut store = TokonomiStore::open_in_memory()?;
    let pass = |store: &mut TokonomiStore, traces| -> TestResult {
        let mut policy = default_capture();
        policy.traces = traces;
        Collector::new(store)?.scan_and_capture(store, &sources, None, &blobs, &policy)?;
        Ok(())
    };
    let path = root.join("active.jsonl");
    let first = rollout("session", "2026-04-05");
    historical(&path, first.as_bytes(), 1)?;
    pass(&mut store, true)?;
    assert_eq!(store.list_trace_chunks(None)?.len(), 1);
    HubStore::from_store(store.clone()).delete_traces(
        &blobs,
        &TraceDeletion::Session {
            machine_id: store.local_machine_id()?,
            tool: Tool::Codex,
            session_id: "session".into(),
        },
    )?;
    assert!(store.list_trace_chunks(None)?.is_empty());
    fs::remove_file(path)?;
    let second = rollout("session", "2026-04-06");
    let appended = format!("{}\n", second.lines().last().ok_or("no second event")?);
    let packed = root.join("active.jsonl.zst");
    compressed(&packed, &format!("{first}{appended}"))?;
    pass(&mut store, false)?;
    assert_eq!(store.query_local_events(&QueryFilter::default())?.len(), 2);
    assert!(store.list_trace_chunks(None)?.is_empty());
    assert!(store.get_trace_cursor(&packed.to_string_lossy())?.is_none());
    pass(&mut store, true)?;
    let chunks = store.list_trace_chunks(None)?;
    assert_eq!(chunks.len(), 1);
    let stored = blobs
        .get(&chunks[0].blob_key)?
        .ok_or("missing appended content")?;
    assert_eq!(decode_chunk(&stored)?, appended.as_bytes());
    Ok(())
}

// Covers: R-TITLE-1 R-TITLE-2 R-TITLE-8
#[test]
fn codex_title_backfill_survives_broken_index_and_clears_on_explicit_removal() -> TestResult {
    let home = TempDir::new()?;
    let root = home.path().join("sessions");
    fs::create_dir(&root)?;
    historical(
        &root.join("rollout.jsonl"),
        rollout("thread", "2025-01-03").as_bytes(),
        100,
    )?;
    let index = home.path().join("session_index.jsonl");
    let db = home.path().join("store.sqlite");
    let sources = SourcesConfig::from([(Tool::Codex, vec![root])]);
    let blobs = LocalFsBlobStore::new(home.path());
    let pass = |expected: Option<&str>| -> TestResult {
        let mut store = TokonomiStore::open(&db)?;
        Collector::new(&store)?.scan_and_capture(
            &mut store,
            &sources,
            None,
            &blobs,
            &default_capture(),
        )?;
        assert_eq!(
            store
                .session_title(&store.local_machine_id()?, Tool::Codex, "thread")?
                .as_deref(),
            expected
        );
        Ok(())
    };
    pass(None)?;
    fs::write(
        &index,
        "{\"id\":\"thread\",\"thread_name\":\"Backfilled\"}\n",
    )?;
    pass(Some("Backfilled"))?;
    fs::write(&index, "{\"id\":\"thread\",\"thread_name\":\"Renamed\"}\n")?;
    pass(Some("Renamed"))?;
    fs::write(&index, "{\"id\":\"thread\",\"thread_name\":")?;
    pass(Some("Renamed"))?;
    fs::remove_file(&index)?;
    pass(Some("Renamed"))?;
    fs::write(&index, "{\"id\":\"thread\",\"thread_name\":\"\"}\n")?;
    pass(None)
}
