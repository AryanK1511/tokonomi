use std::path::Path;

use serde_json::Value;
use tokonomi_integrations::config::{
    TokonomiConfig, default_tokonomi_config_json, parse_tokonomi_config,
};

use crate::config::default_source_dirs;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum CreateOutcome {
    Created,
    AlreadyExists,
}

pub fn build_initial_config(home: &Path) -> TokonomiConfig {
    parse_tokonomi_config(&initial_config_json(home)).unwrap_or_default()
}

pub fn initial_config_json(home: &Path) -> String {
    let dirs = default_source_dirs(home);
    let mut entries = serde_json::Map::new();
    for id in dirs.registry.tools() {
        if let Some(m) =
            tokonomi_integrations::registry::builtin(id).filter(|m| m.include_in_initial_config())
        {
            entries.insert(
                id.as_str().to_owned(),
                serde_json::json!({"enabled":true, (m.setting):dirs.dirs(id)}),
            );
        }
    }
    let sources = Value::Object(entries);
    let subscriptions: Vec<_> = tokonomi_integrations::config::initial_subscriptions(home)
        .map(|(provider, plan)| serde_json::json!({ "provider": provider, "plan": plan }))
        .collect();
    let db_path = home.join(".local/share/tokonomi/tokonomi.sqlite");
    default_tokonomi_config_json()
        .replacen(
            "\"db_path\": null",
            &format!(
                "\"db_path\": {}",
                serde_json::to_string(&db_path).unwrap_or_else(|_| "null".into())
            ),
            1,
        )
        .replacen("\"sources\": {}", &format!("\"sources\": {sources}"), 1)
        .replacen(
            "\"subscriptions\": []",
            &format!("\"subscriptions\": {}", Value::Array(subscriptions)),
            1,
        )
}

pub fn create_config_no_clobber(path: &Path, contents: &str) -> std::io::Result<CreateOutcome> {
    std::fs::create_dir_all(path.parent().unwrap_or_else(|| Path::new(".")))?;
    if tokonomi_core::fs::create_no_clobber(path, contents.as_bytes())? {
        Ok(CreateOutcome::Created)
    } else {
        Ok(CreateOutcome::AlreadyExists)
    }
}
