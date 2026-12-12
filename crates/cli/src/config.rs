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
        None if !default_path.exists() => {
            let home = home_dir().unwrap_or_else(|| PathBuf::from("."));
            return Ok(tokonomi_agent::init::build_initial_config(&home));
        }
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
    if let Some(path) = explicit {
        return path.to_path_buf();
    }
    let share = home.join(".local").join("share").join("tokonomi");
    let legacy = share.join("hub.sqlite");
    if legacy.exists() {
        return legacy;
    }
    config_db_path.map_or_else(|| share.join("tokonomi.sqlite"), Path::to_path_buf)
}

pub(crate) fn configured_db_path(explicit_config: Option<&Path>) -> Option<PathBuf> {
    let path = explicit_config.map_or_else(default_config_path, Path::to_path_buf);
    load_config(Some(&path), &path).ok()?.db_path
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
