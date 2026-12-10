use std::path::{Path, PathBuf};

use tokonomi_core::config::{ConfigError, TokonomiConfig, parse_tokonomi_config};
use tokonomi_core::model::sha256_hex;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConfigReloadOutcome {
    Unchanged,
    Reloaded { revision: String },
    RejectedKeptPrevious { error: String },
}

#[derive(Debug)]
pub struct LiveConfigLoader {
    path: PathBuf,
    active: TokonomiConfig,
    revision: Option<String>,
    rejected_revision: Option<String>,
}

fn read_config(path: &Path) -> Result<Option<(TokonomiConfig, String)>, ConfigError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(ConfigError {
                message: format!("{}: {err}", path.display()),
                line: None,
                column: None,
            });
        }
    };
    let revision = sha256_hex(&bytes);
    let text = std::str::from_utf8(&bytes).map_err(|e| ConfigError {
        message: format!("{}: {e}", path.display()),
        line: None,
        column: None,
    })?;
    Ok(Some((parse_tokonomi_config(text)?, revision)))
}

impl LiveConfigLoader {
    pub fn load(path: PathBuf) -> Result<Self, ConfigError> {
        let (active, revision) = match read_config(&path)? {
            Some((config, revision)) => (config, Some(revision)),
            None => (TokonomiConfig::default(), None),
        };
        Ok(Self {
            path,
            active,
            revision,
            rejected_revision: None,
        })
    }

    pub fn reload_if_changed(&mut self) -> ConfigReloadOutcome {
        let disk_revision = std::fs::read(&self.path).ok().map(|b| sha256_hex(&b));
        if disk_revision.is_none()
            || disk_revision == self.revision
            || disk_revision == self.rejected_revision
        {
            return ConfigReloadOutcome::Unchanged;
        }
        match read_config(&self.path) {
            Ok(Some((config, revision))) => {
                self.active = config;
                self.revision = Some(revision.clone());
                self.rejected_revision = None;
                ConfigReloadOutcome::Reloaded { revision }
            }
            Ok(None) => ConfigReloadOutcome::Unchanged,
            Err(err) => {
                self.rejected_revision = disk_revision;
                ConfigReloadOutcome::RejectedKeptPrevious { error: err.message }
            }
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn active(&self) -> &TokonomiConfig {
        &self.active
    }

    pub fn revision(&self) -> Option<&str> {
        self.revision.as_deref()
    }
}
