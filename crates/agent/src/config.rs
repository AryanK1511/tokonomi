use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tokonomi_core::config::CollectionPolicy;
use tokonomi_core::model::Tool;

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourcesConfig {
    pub claude_projects_dir: Option<PathBuf>,
    pub codex_sessions_dir: Option<PathBuf>,
    #[serde(default)]
    pub antigravity_dirs: Vec<PathBuf>,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct WatcherConfig {
    pub debounce_ms: u64,
    pub rescan_interval_secs: u64,
    pub wake_jump_threshold_secs: u64,
}

impl Default for WatcherConfig {
    fn default() -> Self {
        Self {
            debounce_ms: 300,
            rescan_interval_secs: 300,
            wake_jump_threshold_secs: 30,
        }
    }
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

pub fn resolve_effective_sources(
    configured: &SourcesConfig,
    use_default_antigravity: bool,
) -> SourcesConfig {
    let home = home_dir();
    let claude_projects_dir = configured
        .claude_projects_dir
        .clone()
        .or_else(|| home.as_ref().map(|h| h.join(".claude").join("projects")));
    let codex_sessions_dir = configured
        .codex_sessions_dir
        .clone()
        .or_else(|| home.as_ref().map(|h| h.join(".codex").join("sessions")));

    let mut antigravity_dirs = configured.antigravity_dirs.clone();
    if use_default_antigravity && antigravity_dirs.is_empty() {
        if let Some(ref h) = home {
            antigravity_dirs.push(
                h.join(".gemini")
                    .join("antigravity-cli")
                    .join("conversations"),
            );
            let orca_sessions = h
                .join("Library")
                .join("Application Support")
                .join("orca")
                .join("agy-sessions");
            if let Ok(entries) = std::fs::read_dir(&orca_sessions) {
                let mut session_dirs: Vec<PathBuf> = entries
                    .flatten()
                    .map(|e| e.path().join("conversations"))
                    .filter(|p| p.is_dir())
                    .collect();
                session_dirs.sort();
                antigravity_dirs.extend(session_dirs);
            }
        }
    }

    SourcesConfig {
        claude_projects_dir,
        codex_sessions_dir,
        antigravity_dirs,
    }
}

pub fn filter_sources_by_policy(
    sources: &SourcesConfig,
    policy: &CollectionPolicy,
) -> SourcesConfig {
    SourcesConfig {
        claude_projects_dir: sources
            .claude_projects_dir
            .clone()
            .filter(|_| policy.allows_tool(Tool::ClaudeCode)),
        codex_sessions_dir: sources
            .codex_sessions_dir
            .clone()
            .filter(|_| policy.allows_tool(Tool::Codex)),
        antigravity_dirs: if policy.allows_tool(Tool::Antigravity) {
            sources.antigravity_dirs.clone()
        } else {
            Vec::new()
        },
    }
}
