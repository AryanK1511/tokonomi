use std::path::{Path, PathBuf};

use thiserror::Error;
use tokonomi_core::config::{
    ConfigError as TokonomiConfigError, TokonomiConfig, parse_tokonomi_config,
};

pub use tokonomi_agent::config::{SourcesConfig, WatcherConfig, resolve_sources};

pub type LocalConfig = TokonomiConfig;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("explicit config file not found: {0}")]
    MissingExplicitFile(PathBuf),
    #[error("failed to read config: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid JSON config: {0}")]
    Parse(#[from] TokonomiConfigError),
}

pub fn load_config(
    explicit_path: Option<&Path>,
    default_path: &Path,
) -> Result<LocalConfig, ConfigError> {
    let path = match explicit_path {
        Some(path) if !path.exists() => {
            return Err(ConfigError::MissingExplicitFile(path.to_path_buf()));
        }
        Some(path) => path,
        None if !default_path.exists() => return Ok(LocalConfig::default()),
        None => default_path,
    };
    Ok(parse_tokonomi_config(&std::fs::read_to_string(path)?)?)
}

pub(crate) use tokonomi_agent::config::home_dir;

pub fn resolve_hub_db_path(
    explicit: Option<&Path>,
    config_db_path: Option<&Path>,
    home: &Path,
) -> PathBuf {
    let _ = (explicit, config_db_path, home);
    todo!("R-INIT-15")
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_path_is_json_under_home() {
        assert!(default_config_path().ends_with(".config/tokonomi/config.json"));
    }
}
