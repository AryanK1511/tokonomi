use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokonomi_core::config::{CollectionPolicy, Subscription};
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

#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalConfig {
    pub db_path: Option<PathBuf>,
    #[serde(default)]
    pub sources: SourcesConfig,
    #[serde(default)]
    pub subscriptions: Vec<Subscription>,
    #[serde(default)]
    pub watcher: WatcherConfig,
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("explicit config file not found: {0}")]
    MissingExplicitFile(PathBuf),
    #[error("failed to read config: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid JSON config: {0}")]
    Parse(#[from] serde_json::Error),
}

pub fn load_config(
    explicit_path: Option<&Path>,
    default_path: &Path,
) -> Result<LocalConfig, ConfigError> {
    match explicit_path {
        Some(path) => {
            if !path.exists() {
                return Err(ConfigError::MissingExplicitFile(path.to_path_buf()));
            }
            let content = std::fs::read_to_string(path)?;
            Ok(serde_json::from_str(&content)?)
        }
        None => {
            if !default_path.exists() {
                return Ok(LocalConfig::default());
            }
            let content = std::fs::read_to_string(default_path)?;
            Ok(serde_json::from_str(&content)?)
        }
    }
}

pub(crate) fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

pub(crate) fn default_config_path() -> PathBuf {
    home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".config")
        .join("tokonomi")
        .join("config.json")
}

pub(crate) fn default_db_path() -> PathBuf {
    home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".local")
        .join("share")
        .join("tokonomi")
        .join("tokonomi.sqlite")
}

pub(crate) fn resolve_effective_sources(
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_path_is_json_under_home() {
        assert!(default_config_path().ends_with(".config/tokonomi/config.json"));
    }
}
