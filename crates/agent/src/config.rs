use std::path::{Path, PathBuf};

use tokonomi_core::config::SourcesSection;

pub use tokonomi_core::config::WatcherSection as WatcherConfig;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SourcesConfig {
    pub claude_projects_dirs: Vec<PathBuf>,
    pub codex_sessions_dirs: Vec<PathBuf>,
    pub antigravity_dirs: Vec<PathBuf>,
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

pub fn resolve_sources(configured: &SourcesSection, home: &Path) -> SourcesConfig {
    let _ = (configured, home);
    todo!("R-INIT-3..R-INIT-6")
}
