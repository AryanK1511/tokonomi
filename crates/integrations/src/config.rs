use std::path::{Path, PathBuf};

use crate::registry::Registry;
use crate::tools::TOOLS;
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

pub(crate) fn plan_label(value: Option<&serde_json::Value>) -> String {
    value
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_lowercase()
}

pub fn initial_subscriptions(
    home: &Path,
) -> impl Iterator<Item = (&'static str, &'static str)> + '_ {
    TOOLS.iter().filter_map(move |tool| {
        let source = tool.subscription.as_ref()?;
        Some((source.provider, source.detect?(home)?))
    })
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
