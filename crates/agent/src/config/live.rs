use std::path::{Path, PathBuf};

use tokonomi_core::model::sha256_hex;
use tokonomi_integrations::config::{ConfigError, TokonomiConfig, parse_tokonomi_config};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConfigReloadOutcome {
    Unchanged,
    Reloaded { revision: String },
    RejectedKeptPrevious { error: String },
}

#[derive(Debug, Clone)]
pub struct LiveConfigLoader {
    path: PathBuf,
    active_db: Option<PathBuf>,
    active: TokonomiConfig,
    revision: Option<String>,
    rejected_revision: Option<String>,
}

fn read_config(
    path: &Path,
    active_db: Option<&Path>,
) -> Result<Option<(TokonomiConfig, String)>, ConfigError> {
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
    Ok(Some((
        tokonomi_integrations::config::parse_at(path, text, active_db)?,
        revision,
    )))
}

impl LiveConfigLoader {
    pub fn load(path: PathBuf) -> Result<Self, ConfigError> {
        Self::load_for_db(path, None)
    }

    pub fn load_for_db(path: PathBuf, active_db: Option<PathBuf>) -> Result<Self, ConfigError> {
        let (active, revision) = match read_config(&path, active_db.as_deref())? {
            Some((config, revision)) => (config, Some(revision)),
            None => (parse_tokonomi_config("{}")?, None),
        };
        Ok(Self {
            path,
            active_db,
            active,
            revision,
            rejected_revision: None,
        })
    }

    pub fn reload_if_changed(&mut self) -> ConfigReloadOutcome {
        let disk_revision = std::fs::read(&self.path).ok().map(|b| sha256_hex(&b));
        if disk_revision.is_none() {
            return ConfigReloadOutcome::Unchanged;
        }
        match read_config(&self.path, self.active_db.as_deref()) {
            Ok(Some((config, revision))) => {
                if self.revision.as_ref() == Some(&revision) && self.active == config {
                    self.rejected_revision = None;
                    return ConfigReloadOutcome::Unchanged;
                }
                self.active = config;
                self.revision = Some(revision.clone());
                self.rejected_revision = None;
                ConfigReloadOutcome::Reloaded { revision }
            }
            Ok(None) => ConfigReloadOutcome::Unchanged,
            Err(err) => {
                if disk_revision == self.rejected_revision {
                    return ConfigReloadOutcome::Unchanged;
                }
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
