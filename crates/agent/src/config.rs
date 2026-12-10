use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct SourcesConfig {
    pub claude_projects_dir: Option<PathBuf>,
    pub codex_sessions_dir: Option<PathBuf>,
    #[serde(default)]
    pub antigravity_dirs: Vec<PathBuf>,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WatcherConfig {
    #[serde(default = "default_debounce_ms")]
    pub debounce_ms: u64,
    #[serde(default = "default_rescan_interval_secs")]
    pub rescan_interval_secs: u64,
    #[serde(default = "default_wake_jump_threshold_secs")]
    pub wake_jump_threshold_secs: u64,
}

fn default_debounce_ms() -> u64 {
    300
}

fn default_rescan_interval_secs() -> u64 {
    300
}

fn default_wake_jump_threshold_secs() -> u64 {
    30
}

impl Default for WatcherConfig {
    fn default() -> Self {
        Self {
            debounce_ms: default_debounce_ms(),
            rescan_interval_secs: default_rescan_interval_secs(),
            wake_jump_threshold_secs: default_wake_jump_threshold_secs(),
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct AgentConfig {
    pub db_path: Option<PathBuf>,
    pub credentials_path: Option<PathBuf>,
    pub state_path: Option<PathBuf>,
    #[serde(default)]
    pub sources: SourcesConfig,
    #[serde(default)]
    pub watcher: WatcherConfig,
    #[serde(default)]
    pub allow_insecure_http: bool,
}

#[derive(Debug, Error)]
pub enum AgentConfigError {
    #[error("explicit config file not found: {0}")]
    MissingExplicitFile(PathBuf),
    #[error("failed to read agent config: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid JSON agent config: {0}")]
    Parse(#[from] serde_json::Error),
}

pub fn load_agent_config(
    explicit_path: Option<&Path>,
    default_path: &Path,
) -> Result<AgentConfig, AgentConfigError> {
    match explicit_path {
        Some(path) => {
            if !path.exists() {
                return Err(AgentConfigError::MissingExplicitFile(path.to_path_buf()));
            }
            let content = std::fs::read_to_string(path)?;
            Ok(serde_json::from_str(&content)?)
        }
        None => {
            if !default_path.exists() {
                return Ok(AgentConfig::default());
            }
            let content = std::fs::read_to_string(default_path)?;
            Ok(serde_json::from_str(&content)?)
        }
    }
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

pub fn default_agent_config_path() -> PathBuf {
    home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".config")
        .join("tokonomi")
        .join("config.json")
}

pub fn default_credentials_path() -> PathBuf {
    home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".config")
        .join("tokonomi")
        .join("credentials.json")
}

pub fn default_db_path() -> PathBuf {
    home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".local")
        .join("share")
        .join("tokonomi")
        .join("tokonomi.sqlite")
}

pub fn default_agent_state_path() -> PathBuf {
    home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".local")
        .join("share")
        .join("tokonomi")
        .join("agent-state.json")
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

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn default_paths_and_existing_default_config_load() -> Result<(), Box<dyn std::error::Error>> {
        if let Some(home) = std::env::var_os("HOME") {
            assert_eq!(home_dir(), Some(PathBuf::from(&home)));
            assert!(default_agent_config_path().starts_with(&home));
        }
        assert!(default_agent_config_path().ends_with("config.json"));
        assert!(default_credentials_path().ends_with("credentials.json"));
        assert!(default_db_path().ends_with("tokonomi.sqlite"));
        assert!(default_agent_state_path().ends_with("agent-state.json"));

        let dir = TempDir::new()?;
        let def = dir.path().join("config.json");
        std::fs::write(&def, r#"{"allow_insecure_http":true}"#)?;
        let loaded = load_agent_config(None, &def)?;
        assert!(loaded.allow_insecure_http);

        let custom = SourcesConfig {
            claude_projects_dir: Some(dir.path().join("c")),
            codex_sessions_dir: Some(dir.path().join("x")),
            antigravity_dirs: vec![dir.path().join("a")],
        };
        let resolved = resolve_effective_sources(&custom, false);
        assert_eq!(resolved, custom);
        assert_eq!(resolve_effective_sources(&custom, true), custom);
        assert!(
            resolve_effective_sources(&SourcesConfig::default(), false)
                .antigravity_dirs
                .is_empty()
        );

        let resolved_defaults = resolve_effective_sources(&SourcesConfig::default(), true);
        if home_dir().is_some() {
            assert!(resolved_defaults.claude_projects_dir.is_some());
            assert!(resolved_defaults.codex_sessions_dir.is_some());
            assert!(!resolved_defaults.antigravity_dirs.is_empty());
        }
        Ok(())
    }
}
