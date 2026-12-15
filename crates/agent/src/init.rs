use std::path::Path;

use serde_json::json;
use tokonomi_integrations::config::{
    TokonomiConfig, default_config_document, initial_subscriptions, parse_tokonomi_config,
};

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum CreateOutcome {
    Created,
    AlreadyExists,
}

pub fn build_initial_config(home: &Path) -> TokonomiConfig {
    parse_tokonomi_config(&initial_config_json(home)).unwrap_or_default()
}

pub fn initial_config_json(home: &Path) -> String {
    let mut config = default_config_document();
    let db_path = home.join(".local/share/tokonomi/tokonomi.sqlite");
    config["db_path"] = json!(
        std::path::absolute(&db_path)
            .unwrap_or(db_path)
            .to_string_lossy()
    );
    config["subscriptions"] = initial_subscriptions(home)
        .map(|(provider, plan)| json!({"id": provider, "provider": provider, "plan": plan}))
        .collect();
    format!("{config:#}\n")
}

pub fn create_config_no_clobber(path: &Path, contents: &str) -> std::io::Result<CreateOutcome> {
    std::fs::create_dir_all(path.parent().unwrap_or_else(|| Path::new(".")))?;
    if tokonomi_core::fs::create_no_clobber(path, contents.as_bytes())? {
        Ok(CreateOutcome::Created)
    } else {
        Ok(CreateOutcome::AlreadyExists)
    }
}
