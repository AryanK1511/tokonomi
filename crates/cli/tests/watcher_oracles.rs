use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};
use tokonomi_core::model::Tool;

use proptest::prelude::*;
use tempfile::TempDir;
use tokonomi_agent::watcher::{Debouncer, RescanReason, RescanTracker, plan_watch_directories};
use tokonomi_cli::config::{SourcesConfig, WatcherConfig};
use tokonomi_cli::scanner::scan_sources;
use tokonomi_store::TokonomiStore;

// Covers: R-WT-1
#[test]
fn debouncer_coalesces_burst_within_300ms_window() {
    let window = Duration::from_millis(WatcherConfig::default().debounce_ms);
    assert_eq!(window, Duration::from_millis(300));

    let mut debouncer = Debouncer::new(window);
    let t0 = Instant::now();
    let p1 = PathBuf::from("/logs/a.jsonl");
    let p2 = PathBuf::from("/logs/b.jsonl");

    debouncer.push(p1.clone(), t0);
    debouncer.push(p1.clone(), t0 + Duration::from_millis(100));
    debouncer.push(p2.clone(), t0 + Duration::from_millis(200));

    assert_eq!(debouncer.poll_ready(t0 + Duration::from_millis(400)), None);

    let ready = debouncer.poll_ready(t0 + Duration::from_millis(500));
    assert!(ready.is_some());
    if let Some(mut paths) = ready {
        paths.sort();
        assert_eq!(paths, vec![p1, p2]);
    }
    assert_eq!(debouncer.poll_ready(t0 + Duration::from_millis(900)), None);
}

// Covers: R-WT-1
proptest! {
    #[test]
    fn debouncer_never_fires_before_window_elapses(
        window_ms in 50u64..1_000,
        gap_ms in 1u64..49,
    ) {
        let window = Duration::from_millis(window_ms);
        let mut debouncer = Debouncer::new(window);
        let t0 = Instant::now();
        debouncer.push(PathBuf::from("/logs/x.jsonl"), t0);
        prop_assert_eq!(debouncer.poll_ready(t0 + Duration::from_millis(gap_ms)), None);
        let ready = debouncer.poll_ready(t0 + window);
        prop_assert!(ready.is_some());
    }
}

// Covers: R-WT-2
#[test]
fn rescan_tracker_fires_on_startup_5min_periodic_and_wake_jump() {
    let cfg = WatcherConfig::default();
    assert_eq!(cfg.rescan_interval_secs, 300);
    assert_eq!(cfg.wake_jump_threshold_secs, 30);

    let mono0 = Instant::now();
    let wall0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_796_800_000);
    let mut tracker = RescanTracker::new(cfg, mono0, wall0);

    assert_eq!(
        tracker.next_reason(mono0, wall0),
        Some(RescanReason::Startup)
    );
    assert_eq!(
        tracker.next_reason(
            mono0 + Duration::from_secs(10),
            wall0 + Duration::from_secs(10),
        ),
        None
    );

    let mono_5m = mono0 + Duration::from_secs(300);
    let wall_5m = wall0 + Duration::from_secs(300);
    assert_eq!(
        tracker.next_reason(mono_5m, wall_5m),
        Some(RescanReason::Periodic)
    );

    let mono_wake = mono_5m + Duration::from_secs(2);
    let wall_wake = wall_5m + Duration::from_secs(45);
    assert_eq!(
        tracker.next_reason(mono_wake, wall_wake),
        Some(RescanReason::WakeJump)
    );
}

// Covers: R-WT-3
#[test]
fn watcher_plan_tolerates_missing_dirs_and_picks_them_up_later()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let existing_claude = dir.path().join("claude_projects");
    let missing_codex = dir.path().join("codex_sessions");
    std::fs::create_dir_all(&existing_claude)?;

    let sources = SourcesConfig::from([
        (Tool::ClaudeCode, vec![existing_claude]),
        (Tool::Codex, vec![missing_codex.clone()]),
        (Tool::Antigravity, vec![dir.path().join("missing_ag")]),
    ]);

    let plan1 = plan_watch_directories(&sources);
    assert_eq!(plan1.watched.len(), 1);
    assert_eq!(plan1.missing.len(), 2);

    let codex_day = missing_codex.join("2026/12/09");
    std::fs::create_dir_all(&codex_day)?;
    let rollout = codex_day.join("rollout-1.jsonl");
    std::fs::write(
        &rollout,
        concat!(
            r#"{"timestamp":"2026-12-09T12:00:00Z","type":"session_meta","payload":{"id":"s-late","source":"cli"}}"#,
            "\n",
            r#"{"timestamp":"2026-12-09T12:00:01Z","type":"turn_context","payload":{"model":"gpt-5.2-codex"}}"#,
            "\n",
            r#"{"timestamp":"2026-12-09T12:00:02Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":500,"cached_input_tokens":100,"cache_write_input_tokens":0,"output_tokens":50,"reasoning_output_tokens":10,"total_tokens":550},"last_token_usage":{"input_tokens":500,"cached_input_tokens":100,"cache_write_input_tokens":0,"output_tokens":50,"reasoning_output_tokens":10,"total_tokens":550},"last_usage_includes_reasoning":true}}}"#,
            "\n"
        ),
    )?;

    let plan2 = plan_watch_directories(&sources);
    assert_eq!(plan2.watched.len(), 2);
    assert_eq!(plan2.missing.len(), 1);

    let mut store = TokonomiStore::open_in_memory()?;
    let stats = scan_sources(&mut store, &sources)?;
    assert_eq!(stats.events_upserted, 1);
    assert_eq!(store.list_usage_events(None)?.len(), 1);
    Ok(())
}
