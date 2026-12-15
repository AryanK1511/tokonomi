use std::path::{Path, PathBuf};

use crate::registry::Registry;
pub use tokonomi_core::config::*;

pub fn parse_tokonomi_config(input: &str) -> Result<TokonomiConfig, ConfigError> {
    Registry::builtin().parse_config(input, &[])
}

pub fn default_capture() -> CapturePolicy {
    CapturePolicy {
        tools: Registry::builtin().tools(),
        ..CapturePolicy::default()
    }
}

pub fn parse_at(
    path: &Path,
    text: &str,
    active_db: Option<&Path>,
) -> Result<TokonomiConfig, ConfigError> {
    let registry = Registry::discover(path.parent().unwrap_or_else(|| Path::new(".")));
    let db_path = match active_db {
        Some(db) => Some(db.to_owned()),
        None => {
            let document: serde_json::Value = serde_json::from_str(text)?;
            document
                .get("db_path")
                .and_then(|v| v.as_str())
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME")
                        .map(|h| PathBuf::from(h).join(".local/share/tokonomi/tokonomi.sqlite"))
                })
        }
    };
    let known = db_path
        .as_deref()
        .and_then(|p| tokonomi_store::peek_known_tools(p).ok())
        .unwrap_or_default();
    registry.parse_with_history(text, &known)
}
