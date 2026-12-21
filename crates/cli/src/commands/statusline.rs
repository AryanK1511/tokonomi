use crate::cli::CliError;
use crate::config::{default_config_path, default_db_path, load_config};
use std::path::Path;
use tokonomi_store::TokonomiStore;

pub(crate) fn record(args: &[String], now: jiff::Timestamp) -> Result<String, CliError> {
    let path = match args {
        [] => None,
        [flag, path] if flag == "--config" => Some(Path::new(path)),
        _ => {
            return Err(CliError::Args(
                "Usage: tokonomi claude-statusline [--config <path>]".into(),
            ));
        }
    };
    let config = load_config(path, &default_config_path())?;
    let value = serde_json::from_reader(std::io::stdin().lock())
        .map_err(|_| CliError::Args("Expected Claude Code status line JSON on stdin".into()))?;
    if !config
        .sources
        .enabled(tokonomi_core::model::Tool::ClaudeCode)
    {
        return Ok(String::new());
    }
    let samples = tokonomi_integrations::parsers::claude::status_limits(&value, now.as_second());
    if samples.is_empty() {
        return Ok(String::new());
    }
    let db = config.db_path.unwrap_or_else(default_db_path);
    TokonomiStore::open(&db)?.record_plan_usage(&samples)?;
    Ok(samples
        .iter()
        .map(|s| {
            format!(
                "{} {}.{:02}%",
                if s.minutes == 300 { "5h" } else { "7d" },
                s.used_bps / 100,
                s.used_bps % 100
            )
        })
        .collect::<Vec<_>>()
        .join(" · "))
}
