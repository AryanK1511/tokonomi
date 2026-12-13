use crate::cli::CliError;
use crate::config::default_config_path;

use super::hub::{default_db, load_config, open_hub, serve_with_pricing, split_path_flags};

pub(crate) fn run_dashboard(args: &[String]) -> Result<String, CliError> {
    let (rest, db, config) = split_path_flags(args)?;
    if !rest.is_empty() {
        return Err(CliError::Args(format!(
            "unknown argument for `tokonomi dashboard`: {} (usage: tokonomi dashboard [--db <path>] [--config <path>])",
            rest.join(" ")
        )));
    }
    let db = db.unwrap_or_else(|| default_db(config.as_deref()));
    let config = config.unwrap_or_else(default_config_path);
    let hub = load_config(open_hub(&db)?, &config)?;
    serve_with_pricing(hub)?;
    Ok(String::new())
}
