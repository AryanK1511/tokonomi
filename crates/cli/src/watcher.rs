use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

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

    let mut candidates = Vec::new();
    if let Some(ref p) = sources.claude_projects_dir {
        candidates.push(p.clone());
    }
    if let Some(ref p) = sources.codex_sessions_dir {
        candidates.push(p.clone());
    }
    candidates.extend(sources.antigravity_dirs.iter().cloned());

    for dir in candidates {
        if dir.is_dir() {
            watched.push(dir);
        } else {
            missing.push(dir);
        }
    }

    WatchDirectoryPlan { watched, missing }
}
