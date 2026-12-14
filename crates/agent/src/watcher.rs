use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant, SystemTime};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};
use thiserror::Error;

use crate::config::{SourcesConfig, WatcherConfig};

#[derive(Debug)]
pub struct Debouncer {
    window: Duration,
    pending: BTreeSet<PathBuf>,
    last_event: Option<Instant>,
}

impl Debouncer {
    pub fn new(window: Duration) -> Self {
        Self {
            window,
            pending: BTreeSet::new(),
            last_event: None,
        }
    }

    pub fn push(&mut self, path: PathBuf, now: Instant) {
        self.pending.insert(path);
        self.last_event = Some(match self.last_event {
            Some(prev) => prev.max(now),
            None => now,
        });
    }

    pub fn poll_ready(&mut self, now: Instant) -> Option<Vec<PathBuf>> {
        let last = self.last_event?;
        if self.pending.is_empty() {
            self.last_event = None;
            return None;
        }
        if now.saturating_duration_since(last) >= self.window {
            self.last_event = None;
            let ready = std::mem::take(&mut self.pending).into_iter().collect();
            Some(ready)
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RescanReason {
    Startup,
    Periodic,
    WakeJump,
    FsEvents(Vec<PathBuf>),
}

#[derive(Debug)]
pub struct RescanTracker {
    config: WatcherConfig,
    startup_done: bool,
    last_rescan_mono: Instant,
    last_check_mono: Instant,
    last_check_wall: SystemTime,
}

impl RescanTracker {
    pub fn new(config: WatcherConfig, start_mono: Instant, start_wall: SystemTime) -> Self {
        Self {
            config,
            startup_done: false,
            last_rescan_mono: start_mono,
            last_check_mono: start_mono,
            last_check_wall: start_wall,
        }
    }

    pub fn next_reason(&mut self, now_mono: Instant, now_wall: SystemTime) -> Option<RescanReason> {
        if !self.startup_done {
            self.startup_done = true;
            self.last_rescan_mono = now_mono;
            self.last_check_mono = now_mono;
            self.last_check_wall = now_wall;
            return Some(RescanReason::Startup);
        }

        let mono_delta = now_mono.saturating_duration_since(self.last_check_mono);
        let wall_delta = now_wall
            .duration_since(self.last_check_wall)
            .unwrap_or(Duration::ZERO);
        self.last_check_mono = now_mono;
        self.last_check_wall = now_wall;

        let jump = wall_delta.saturating_sub(mono_delta);
        if jump > Duration::from_secs(self.config.wake_jump_threshold_secs) {
            self.last_rescan_mono = now_mono;
            return Some(RescanReason::WakeJump);
        }

        let interval = Duration::from_secs(self.config.rescan_interval_secs);
        if now_mono.saturating_duration_since(self.last_rescan_mono) >= interval {
            self.last_rescan_mono = now_mono;
            return Some(RescanReason::Periodic);
        }

        None
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WatchDirectoryPlan {
    pub watched: Vec<PathBuf>,
    pub missing: Vec<PathBuf>,
}

pub fn plan_watch_directories(sources: &SourcesConfig) -> WatchDirectoryPlan {
    let mut watched = Vec::new();
    let mut missing = Vec::new();

    let candidates = sources.roots().map(|(_, path)| path.to_path_buf());

    for dir in candidates {
        if dir.is_dir() {
            watched.push(dir);
        } else {
            missing.push(dir);
        }
    }

    WatchDirectoryPlan { watched, missing }
}

static SIGNAL_TARGETS: OnceLock<Mutex<Vec<Weak<AtomicBool>>>> = OnceLock::new();
static SIGNAL_HANDLER_INIT: OnceLock<Result<(), String>> = OnceLock::new();

#[derive(Clone, Debug, Default)]
pub struct ShutdownSignal {
    stopped: Arc<AtomicBool>,
}

impl ShutdownSignal {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn trigger(&self) {
        self.stopped.store(true, Ordering::SeqCst);
    }

    pub fn is_triggered(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    pub fn register_os_signals(&self) -> Result<(), WatcherError> {
        let targets = SIGNAL_TARGETS.get_or_init(|| Mutex::new(Vec::new()));
        if let Ok(mut list) = targets.lock() {
            list.push(Arc::downgrade(&self.stopped));
        }
        let init = SIGNAL_HANDLER_INIT.get_or_init(|| {
            ctrlc::set_handler(|| {
                if let Some(targets) = SIGNAL_TARGETS.get()
                    && let Ok(mut list) = targets.lock()
                {
                    list.retain(|weak| {
                        if let Some(flag) = weak.upgrade() {
                            flag.store(true, Ordering::SeqCst);
                            true
                        } else {
                            false
                        }
                    });
                }
            })
            .map_err(|err| err.to_string())
        });
        if let Err(msg) = init {
            return Err(WatcherError::Signal(msg.clone()));
        }
        Ok(())
    }
}

#[derive(Debug, Error)]
pub enum WatcherError {
    #[error("filesystem watcher error: {0}")]
    Notify(String),
    #[error("signal handler error: {0}")]
    Signal(String),
}

pub trait FsWatchBackend: Send {
    fn watch_recursive(&mut self, dir: &Path) -> Result<(), WatcherError>;
    fn unwatch(&mut self, dir: &Path) -> Result<(), WatcherError>;
    fn recv_paths(&mut self, timeout: Duration) -> Vec<PathBuf>;
}

pub struct NotifyWatchBackend {
    watcher: RecommendedWatcher,
    rx: Receiver<notify::Result<Event>>,
}

impl std::fmt::Debug for NotifyWatchBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NotifyWatchBackend").finish_non_exhaustive()
    }
}

fn is_relevant_event(kind: &EventKind) -> bool {
    matches!(
        kind,
        EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_) | EventKind::Any
    )
}

impl NotifyWatchBackend {
    pub fn new() -> Result<Self, WatcherError> {
        let (tx, rx) = mpsc::channel();
        let watcher = notify::recommended_watcher(move |res| {
            let _ = tx.send(res);
        })
        .map_err(|err| WatcherError::Notify(err.to_string()))?;
        Ok(Self { watcher, rx })
    }
}

impl FsWatchBackend for NotifyWatchBackend {
    fn watch_recursive(&mut self, dir: &Path) -> Result<(), WatcherError> {
        self.watcher
            .watch(dir, RecursiveMode::Recursive)
            .map_err(|err| WatcherError::Notify(err.to_string()))
    }

    fn unwatch(&mut self, dir: &Path) -> Result<(), WatcherError> {
        self.watcher
            .unwatch(dir)
            .map_err(|err| WatcherError::Notify(err.to_string()))
    }

    fn recv_paths(&mut self, timeout: Duration) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        let first = self.rx.recv_timeout(timeout);
        for result in first.into_iter().chain(self.rx.try_iter()) {
            match result {
                Ok(event) if is_relevant_event(&event.kind) => paths.extend(event.paths),
                Ok(_) => {}
                Err(err) => eprintln!("warning: filesystem watcher error: {err}"),
            }
        }
        paths
    }
}

pub trait WatcherClock: Send {
    fn now_mono(&mut self) -> Instant;
    fn now_wall(&mut self) -> SystemTime;
}

#[derive(Copy, Clone, Debug, Default)]
pub struct SystemWatcherClock;

impl WatcherClock for SystemWatcherClock {
    fn now_mono(&mut self) -> Instant {
        Instant::now()
    }

    fn now_wall(&mut self) -> SystemTime {
        SystemTime::now()
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct WatcherRunReport {
    pub startup_scans: u64,
    pub periodic_scans: u64,
    pub wake_jump_scans: u64,
    pub fs_event_batches: u64,
    pub recovered_directories: Vec<PathBuf>,
    pub active_watched_directories: Vec<PathBuf>,
}

#[derive(Debug)]
pub struct LiveWatcher<B: FsWatchBackend, C: WatcherClock> {
    backend: B,
    clock: C,
    sources: SourcesConfig,
    config: WatcherConfig,
    poll_interval: Duration,
}

impl<B: FsWatchBackend, C: WatcherClock> LiveWatcher<B, C> {
    pub fn new(
        backend: B,
        clock: C,
        sources: SourcesConfig,
        config: WatcherConfig,
        poll_interval: Duration,
    ) -> Self {
        Self {
            backend,
            clock,
            sources,
            config,
            poll_interval,
        }
    }

    fn reconcile_watches(
        &mut self,
        active: &mut BTreeSet<PathBuf>,
        report: &mut WatcherRunReport,
        is_recovery: bool,
    ) {
        let plan = plan_watch_directories(&self.sources);
        let desired: BTreeSet<_> = plan.watched.iter().collect();
        active.retain(|dir| {
            if desired.contains(dir) {
                return true;
            }
            let _ = self.backend.unwatch(dir);
            false
        });
        for dir in plan.watched {
            if active.contains(&dir) {
                continue;
            }
            if let Err(error) = self.backend.watch_recursive(&dir) {
                eprintln!("warning: cannot watch {}: {error}", dir.display());
            } else {
                active.insert(dir.clone());
                if is_recovery {
                    report.recovered_directories.push(dir);
                }
            }
        }
    }

    pub fn run<F>(
        &mut self,
        shutdown: &ShutdownSignal,
        mut on_reason: F,
    ) -> Result<WatcherRunReport, WatcherError>
    where
        F: FnMut(RescanReason),
    {
        self.run_with_reload(shutdown, |reason| {
            on_reason(reason);
            None
        })
    }

    pub fn run_with_reload(
        &mut self,
        shutdown: &ShutdownSignal,
        mut on_reason: impl FnMut(RescanReason) -> Option<(SourcesConfig, WatcherConfig)>,
    ) -> Result<WatcherRunReport, WatcherError> {
        let start_mono = self.clock.now_mono();
        let start_wall = self.clock.now_wall();
        let mut tracker = RescanTracker::new(self.config, start_mono, start_wall);
        let mut debouncer = Debouncer::new(Duration::from_millis(self.config.debounce_ms));
        let mut active_watches = BTreeSet::new();
        let mut report = WatcherRunReport::default();

        self.reconcile_watches(&mut active_watches, &mut report, false);

        let mut dispatch = |watcher: &mut Self, reason: RescanReason| {
            let count = match &reason {
                RescanReason::Startup => &mut report.startup_scans,
                RescanReason::Periodic => &mut report.periodic_scans,
                RescanReason::WakeJump => &mut report.wake_jump_scans,
                RescanReason::FsEvents(_) => &mut report.fs_event_batches,
            };
            *count = count.saturating_add(1);
            let mut reconcile = matches!(reason, RescanReason::Periodic | RescanReason::WakeJump);
            if let Some((sources, config)) = on_reason(reason) {
                reconcile |= watcher.sources != sources;
                watcher.sources = sources;
                watcher.config = config;
            }
            if reconcile {
                watcher.reconcile_watches(&mut active_watches, &mut report, true);
            }
        };
        if let Some(reason) = tracker.next_reason(start_mono, start_wall) {
            dispatch(self, reason);
        }

        while !shutdown.is_triggered() {
            let incoming = self.backend.recv_paths(self.poll_interval);
            let now_mono = self.clock.now_mono();
            let now_wall = self.clock.now_wall();

            for path in incoming {
                debouncer.push(path, now_mono);
            }

            debouncer.window = Duration::from_millis(self.config.debounce_ms);
            if let Some(ready_paths) = debouncer.poll_ready(now_mono) {
                dispatch(self, RescanReason::FsEvents(ready_paths));
            }
            tracker.config = self.config;
            if let Some(reason) = tracker.next_reason(now_mono, now_wall) {
                dispatch(self, reason);
            }
        }

        report.active_watched_directories = active_watches.iter().cloned().collect();
        for dir in &active_watches {
            let _ = self.backend.unwatch(dir);
        }

        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{AccessKind, CreateKind, ModifyKind, RemoveKind};
    use tempfile::TempDir;

    #[test]
    fn wake_jump_requires_strictly_more_than_threshold() {
        let config = WatcherConfig::default();
        let jump = Duration::from_secs(config.wake_jump_threshold_secs);
        let mono = Instant::now();
        let wall = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let mut tracker = RescanTracker::new(config, mono, wall);
        assert_eq!(tracker.next_reason(mono, wall), Some(RescanReason::Startup));
        let step = Duration::from_secs(1);
        assert_eq!(tracker.next_reason(mono + step, wall + step + jump), None);
        assert_eq!(
            tracker.next_reason(mono + step * 2, wall + step * 2 + jump * 2 + step),
            Some(RescanReason::WakeJump)
        );
    }

    #[test]
    fn notify_backend_debug_and_unwatch_unknown_dir() -> Result<(), Box<dyn std::error::Error>> {
        let mut backend = NotifyWatchBackend::new()?;
        assert!(format!("{backend:?}").contains("NotifyWatchBackend"));
        let dir = TempDir::new()?;
        assert!(backend.unwatch(dir.path()).is_err());
        Ok(())
    }

    #[test]
    fn relevant_event_filter_excludes_access_only() {
        assert!(is_relevant_event(&EventKind::Create(CreateKind::File)));
        assert!(is_relevant_event(&EventKind::Modify(ModifyKind::Any)));
        assert!(is_relevant_event(&EventKind::Remove(RemoveKind::File)));
        assert!(is_relevant_event(&EventKind::Any));
        assert!(!is_relevant_event(&EventKind::Access(AccessKind::Any)));
    }

    #[test]
    fn reconcile_unwatches_vanished_directory() -> Result<(), Box<dyn std::error::Error>> {
        struct RecordingBackend {
            unwatched: Vec<PathBuf>,
        }
        impl FsWatchBackend for RecordingBackend {
            fn watch_recursive(&mut self, _dir: &Path) -> Result<(), WatcherError> {
                Ok(())
            }
            fn unwatch(&mut self, dir: &Path) -> Result<(), WatcherError> {
                self.unwatched.push(dir.to_path_buf());
                Ok(())
            }
            fn recv_paths(&mut self, _timeout: Duration) -> Vec<PathBuf> {
                Vec::new()
            }
        }

        let dir = TempDir::new()?;
        let watched = dir.path().join("ephemeral");
        std::fs::create_dir_all(&watched)?;
        let sources = SourcesConfig::from([
            (
                tokonomi_core::model::Tool::ClaudeCode,
                vec![watched.clone()],
            ),
            (tokonomi_core::model::Tool::Codex, Vec::new()),
            (tokonomi_core::model::Tool::Antigravity, Vec::new()),
        ]);
        let mut lw = LiveWatcher::new(
            RecordingBackend {
                unwatched: Vec::new(),
            },
            SystemWatcherClock,
            sources,
            WatcherConfig::default(),
            Duration::from_millis(5),
        );
        let mut active = BTreeSet::new();
        let mut report = WatcherRunReport::default();
        lw.reconcile_watches(&mut active, &mut report, false);
        assert!(active.contains(&watched));

        std::fs::remove_dir_all(&watched)?;
        lw.reconcile_watches(&mut active, &mut report, true);
        assert!(!active.contains(&watched));
        assert_eq!(lw.backend.unwatched, vec![watched]);
        Ok(())
    }

    #[test]
    fn reload_replaces_watches_and_updates_timing_without_restarting()
    -> Result<(), Box<dyn std::error::Error>> {
        #[derive(Default)]
        struct OnePoll {
            shutdown: ShutdownSignal,
            watched: Vec<PathBuf>,
            unwatched: Vec<PathBuf>,
        }
        impl FsWatchBackend for OnePoll {
            fn watch_recursive(&mut self, dir: &Path) -> Result<(), WatcherError> {
                self.watched.push(dir.to_owned());
                Ok(())
            }
            fn unwatch(&mut self, dir: &Path) -> Result<(), WatcherError> {
                self.unwatched.push(dir.to_owned());
                Ok(())
            }
            fn recv_paths(&mut self, _: Duration) -> Vec<PathBuf> {
                self.shutdown.trigger();
                vec![
                    self.watched
                        .last()
                        .cloned()
                        .unwrap_or_default()
                        .join("log.jsonl"),
                ]
            }
        }
        let old = TempDir::new()?;
        let new = TempDir::new()?;
        let sources = |dir: &TempDir| {
            SourcesConfig::from([(
                tokonomi_core::model::Tool::Codex,
                vec![dir.path().to_owned()],
            )])
        };
        let backend = OnePoll::default();
        let shutdown = backend.shutdown.clone();
        let mut watcher = LiveWatcher::new(
            backend,
            SystemWatcherClock,
            sources(&old),
            WatcherConfig::default(),
            Duration::ZERO,
        );
        let report = watcher.run_with_reload(&shutdown, |reason| {
            (reason == RescanReason::Startup).then(|| {
                (
                    sources(&new),
                    WatcherConfig {
                        debounce_ms: 0,
                        rescan_interval_secs: 0,
                        ..WatcherConfig::default()
                    },
                )
            })
        })?;
        assert_eq!(report.active_watched_directories, [new.path()]);
        assert_eq!(watcher.backend.watched, [old.path(), new.path()]);
        assert_eq!(watcher.backend.unwatched, [old.path(), new.path()]);
        assert_eq!(report.startup_scans, 1);
        assert_eq!(report.fs_event_batches, 1);
        assert_eq!(report.periodic_scans, 1);
        Ok(())
    }

    #[test]
    fn startup_reload_replaces_watches_before_any_other_reconciliation()
    -> Result<(), Box<dyn std::error::Error>> {
        #[derive(Default)]
        struct Recording {
            watched: Vec<PathBuf>,
            unwatched: Vec<PathBuf>,
        }
        impl FsWatchBackend for Recording {
            fn watch_recursive(&mut self, dir: &Path) -> Result<(), WatcherError> {
                self.watched.push(dir.to_owned());
                Ok(())
            }
            fn unwatch(&mut self, dir: &Path) -> Result<(), WatcherError> {
                self.unwatched.push(dir.to_owned());
                Ok(())
            }
            fn recv_paths(&mut self, _: Duration) -> Vec<PathBuf> {
                Vec::new()
            }
        }
        let old = TempDir::new()?;
        let new = TempDir::new()?;
        let sources = |dir: &TempDir| {
            SourcesConfig::from([(
                tokonomi_core::model::Tool::Codex,
                vec![dir.path().to_owned()],
            )])
        };
        let mut watcher = LiveWatcher::new(
            Recording::default(),
            SystemWatcherClock,
            sources(&old),
            WatcherConfig::default(),
            Duration::ZERO,
        );
        let shutdown = ShutdownSignal::new();
        let trigger = shutdown.clone();
        let report = watcher.run_with_reload(&shutdown, |reason| {
            assert_eq!(reason, RescanReason::Startup);
            trigger.trigger();
            Some((sources(&new), WatcherConfig::default()))
        })?;
        assert_eq!(report.startup_scans, 1);
        assert_eq!(report.periodic_scans, 0);
        assert_eq!(report.wake_jump_scans, 0);
        assert_eq!(report.active_watched_directories, [new.path()]);
        assert_eq!(watcher.backend.watched, [old.path(), new.path()]);
        assert_eq!(watcher.backend.unwatched, [old.path(), new.path()]);
        Ok(())
    }

    #[test]
    fn shutdown_signal_allows_repeated_os_signal_registration()
    -> Result<(), Box<dyn std::error::Error>> {
        let first = ShutdownSignal::new();
        first.register_os_signals()?;
        drop(first);
        let second = ShutdownSignal::new();
        second.register_os_signals()?;
        assert!(!second.is_triggered());

        #[cfg(unix)]
        {
            let pid = std::process::id().to_string();
            let status = std::process::Command::new("kill")
                .args(["-TERM", &pid])
                .status()?;
            assert!(status.success());
            let deadline = Instant::now() + Duration::from_secs(2);
            while !second.is_triggered() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(
                second.is_triggered(),
                "SIGTERM did not trigger ShutdownSignal"
            );
        }
        Ok(())
    }
}
