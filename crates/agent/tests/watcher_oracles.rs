use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use tokonomi_core::model::Tool;

use tempfile::TempDir;
use tokonomi_agent::config::{SourcesConfig, WatcherConfig};
use tokonomi_agent::watcher::{
    FsWatchBackend, LiveWatcher, NotifyWatchBackend, RescanReason, ShutdownSignal,
    SystemWatcherClock, WatcherClock, WatcherError,
};

struct ScriptedStep {
    mono: Instant,
    wall: SystemTime,
    events: Vec<PathBuf>,
    create_dir: Option<PathBuf>,
    trigger_shutdown: bool,
}

struct MockWatchBackend {
    watched: Arc<Mutex<Vec<PathBuf>>>,
    unwatched: Arc<Mutex<Vec<PathBuf>>>,
    clock_mono: Arc<Mutex<Instant>>,
    clock_wall: Arc<Mutex<SystemTime>>,
    steps: Arc<Mutex<VecDeque<ScriptedStep>>>,
    shutdown: ShutdownSignal,
}

struct SharedClock {
    mono: Arc<Mutex<Instant>>,
    wall: Arc<Mutex<SystemTime>>,
}

impl WatcherClock for SharedClock {
    fn now_mono(&mut self) -> Instant {
        self.mono
            .lock()
            .map(|g| *g)
            .unwrap_or_else(|_| Instant::now())
    }

    fn now_wall(&mut self) -> SystemTime {
        self.wall
            .lock()
            .map(|g| *g)
            .unwrap_or(SystemTime::UNIX_EPOCH)
    }
}

impl FsWatchBackend for MockWatchBackend {
    fn watch_recursive(&mut self, dir: &Path) -> Result<(), WatcherError> {
        if let Ok(mut w) = self.watched.lock() {
            w.push(dir.to_path_buf());
        }
        Ok(())
    }

    fn unwatch(&mut self, dir: &Path) -> Result<(), WatcherError> {
        if let Ok(mut u) = self.unwatched.lock() {
            u.push(dir.to_path_buf());
        }
        Ok(())
    }

    fn recv_paths(&mut self, _timeout: Duration) -> Vec<PathBuf> {
        let next = self.steps.lock().ok().and_then(|mut q| q.pop_front());
        match next {
            Some(step) => {
                if let Some(dir) = step.create_dir {
                    let _ = std::fs::create_dir_all(dir);
                }
                if let Ok(mut m) = self.clock_mono.lock() {
                    *m = step.mono;
                }
                if let Ok(mut w) = self.clock_wall.lock() {
                    *w = step.wall;
                }
                if step.trigger_shutdown {
                    self.shutdown.trigger();
                }
                step.events
            }
            None => {
                self.shutdown.trigger();
                Vec::new()
            }
        }
    }
}

// Covers: R-AGNT-5, R-AGNT-8
#[test]
fn live_notify_watcher_detects_real_file_changes_debounces_and_shuts_down_cleanly()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let claude_dir = dir.path().join("claude_projects");
    std::fs::create_dir_all(&claude_dir)?;

    let sources = SourcesConfig::from([
        (Tool::ClaudeCode, vec![claude_dir.clone()]),
        (Tool::Codex, Vec::new()),
        (Tool::Antigravity, Vec::new()),
    ]);
    let cfg = WatcherConfig {
        debounce_ms: 100,
        rescan_interval_secs: 300,
        wake_jump_threshold_secs: 30,
    };

    let backend = NotifyWatchBackend::new()?;
    let mut watcher = LiveWatcher::new(
        backend,
        SystemWatcherClock,
        sources,
        cfg,
        Duration::from_millis(25),
    );
    let shutdown = ShutdownSignal::new();
    let shutdown_bg = shutdown.clone();
    let write_dir = claude_dir.clone();

    let writer = thread::spawn(move || {
        thread::sleep(Duration::from_millis(80));
        let f = write_dir.join("sess.jsonl");
        let _ = std::fs::write(&f, "{\"a\":1}\n");
        thread::sleep(Duration::from_millis(20));
        let _ = std::fs::write(&f, "{\"a\":1}\n{\"a\":2}\n");
        thread::sleep(Duration::from_millis(350));
        shutdown_bg.trigger();
    });

    let mut reasons = Vec::new();
    let report = watcher.run(&shutdown, |reason| {
        reasons.push(reason);
    })?;
    let _ = writer.join();

    assert_eq!(report.startup_scans, 1);
    assert!(
        report.fs_event_batches >= 1,
        "expected at least one debounced FS event batch, got reasons={reasons:?}"
    );
    assert!(matches!(reasons.first(), Some(RescanReason::Startup)));
    assert!(
        reasons
            .iter()
            .any(|r| matches!(r, RescanReason::FsEvents(paths) if !paths.is_empty()))
    );
    assert_eq!(report.active_watched_directories, vec![claude_dir]);
    Ok(())
}

// Covers: R-AGNT-5, R-AGNT-6, R-AGNT-7, R-AGNT-8
#[test]
fn live_watcher_handles_debounce_periodic_wake_jump_missing_dir_recovery_and_shutdown()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let existing_claude = dir.path().join("claude");
    let missing_codex = dir.path().join("codex");
    std::fs::create_dir_all(&existing_claude)?;

    let sources = SourcesConfig::from([
        (Tool::ClaudeCode, vec![existing_claude.clone()]),
        (Tool::Codex, vec![missing_codex.clone()]),
        (Tool::Antigravity, Vec::new()),
    ]);
    let cfg = WatcherConfig::default();

    let mono0 = Instant::now();
    let wall0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_796_800_000);
    let clock_mono = Arc::new(Mutex::new(mono0));
    let clock_wall = Arc::new(Mutex::new(wall0));
    let shutdown = ShutdownSignal::new();

    let file_a = existing_claude.join("a.jsonl");
    let file_b = existing_claude.join("b.jsonl");

    let steps = VecDeque::from(vec![
        // Push burst of FS events within 300ms window
        ScriptedStep {
            mono: mono0 + Duration::from_millis(50),
            wall: wall0 + Duration::from_millis(50),
            events: vec![file_a.clone()],
            create_dir: None,
            trigger_shutdown: false,
        },
        ScriptedStep {
            mono: mono0 + Duration::from_millis(150),
            wall: wall0 + Duration::from_millis(150),
            events: vec![file_a.clone(), file_b.clone()],
            create_dir: None,
            trigger_shutdown: false,
        },
        // Still within 300ms of last event (150 + 200 = 350 < 450)
        ScriptedStep {
            mono: mono0 + Duration::from_millis(350),
            wall: wall0 + Duration::from_millis(350),
            events: Vec::new(),
            create_dir: None,
            trigger_shutdown: false,
        },
        // Now >= 300ms after last event (150 + 300 = 450) -> debounced FsEvents fires!
        ScriptedStep {
            mono: mono0 + Duration::from_millis(500),
            wall: wall0 + Duration::from_millis(500),
            events: Vec::new(),
            create_dir: None,
            trigger_shutdown: false,
        },
        // 5 minutes later -> Periodic rescan + missing_codex now created & recovered!
        ScriptedStep {
            mono: mono0 + Duration::from_secs(300),
            wall: wall0 + Duration::from_secs(300),
            events: Vec::new(),
            create_dir: Some(missing_codex.clone()),
            trigger_shutdown: false,
        },
        // Wake jump: +2s mono, +45s wall (> 30s jump) -> WakeJump rescan!
        ScriptedStep {
            mono: mono0 + Duration::from_secs(302),
            wall: wall0 + Duration::from_secs(345),
            events: Vec::new(),
            create_dir: None,
            trigger_shutdown: false,
        },
        // Clean shutdown
        ScriptedStep {
            mono: mono0 + Duration::from_secs(303),
            wall: wall0 + Duration::from_secs(346),
            events: Vec::new(),
            create_dir: None,
            trigger_shutdown: true,
        },
    ]);

    let watched_log = Arc::new(Mutex::new(Vec::new()));
    let unwatched_log = Arc::new(Mutex::new(Vec::new()));
    let backend = MockWatchBackend {
        watched: Arc::clone(&watched_log),
        unwatched: Arc::clone(&unwatched_log),
        clock_mono: Arc::clone(&clock_mono),
        clock_wall: Arc::clone(&clock_wall),
        steps: Arc::new(Mutex::new(steps)),
        shutdown: shutdown.clone(),
    };
    let clock = SharedClock {
        mono: clock_mono,
        wall: clock_wall,
    };

    let mut watcher = LiveWatcher::new(backend, clock, sources, cfg, Duration::from_millis(10));
    let mut reasons = Vec::new();
    let report = watcher.run(&shutdown, |r| reasons.push(r))?;

    let watched_dirs = watched_log.lock().map(|g| g.clone()).unwrap_or_default();
    let unwatched_dirs = unwatched_log.lock().map(|g| g.clone()).unwrap_or_default();
    assert_eq!(
        watched_dirs,
        vec![existing_claude.clone(), missing_codex.clone()]
    );
    assert!(unwatched_dirs.contains(&existing_claude));
    assert!(unwatched_dirs.contains(&missing_codex));

    assert_eq!(report.startup_scans, 1);
    assert_eq!(report.fs_event_batches, 1);
    assert_eq!(report.periodic_scans, 1);
    assert_eq!(report.wake_jump_scans, 1);
    assert_eq!(report.recovered_directories, vec![missing_codex.clone()]);
    assert!(report.active_watched_directories.contains(&existing_claude));
    assert!(report.active_watched_directories.contains(&missing_codex));

    assert_eq!(reasons.len(), 4);
    assert_eq!(reasons[0], RescanReason::Startup);
    assert_eq!(reasons[1], RescanReason::FsEvents(vec![file_a, file_b]));
    assert_eq!(reasons[2], RescanReason::Periodic);
    assert_eq!(reasons[3], RescanReason::WakeJump);
    Ok(())
}
