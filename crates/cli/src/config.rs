use std::path::{Path, PathBuf};

use serde::Deserialize;
use thiserror::Error;
use tokonomi_core::config::Subscription;

pub use tokonomi_agent::config::{
    SourcesConfig, WatcherConfig, filter_sources_by_policy, resolve_effective_sources,
};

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

pub(crate) use tokonomi_agent::config::home_dir;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_path_is_json_under_home() {
        assert!(default_config_path().ends_with(".config/tokonomi/config.json"));
    }
}
