use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use jiff::Timestamp;
use tokonomi_hub::{AuditWriter, HubState, SystemClock};

use crate::cli::{CliError, take_value};
use crate::config::home_dir;

fn default_hub_db_path() -> PathBuf {
    home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".local")
        .join("share")
        .join("tokonomi")
        .join("hub.sqlite")
}

fn default_hub_config_path() -> PathBuf {
    home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".config")
        .join("tokonomi")
        .join("hub.json")
}

type HubArgs = (Vec<String>, PathBuf, PathBuf);

fn split_path_flags(args: &[String]) -> Result<HubArgs, CliError> {
    let mut rest = Vec::new();
    let mut db = None;
    let mut config = None;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--db" {
            db = Some(PathBuf::from(take_value(args, &mut i, "--db")?));
        } else if args[i] == "--config" {
            config = Some(PathBuf::from(take_value(args, &mut i, "--config")?));
        } else {
            rest.push(args[i].clone());
        }
        i += 1;
    }
    Ok((
        rest,
        db.unwrap_or_else(default_hub_db_path),
        config.unwrap_or_else(default_hub_config_path),
    ))
}

fn open_hub(db: &Path) -> Result<HubState, CliError> {
    let audit: AuditWriter = Arc::new(Mutex::new(std::io::stderr()));
    Ok(HubState::open(db, Arc::new(SystemClock), audit)?)
}

fn load_config(state: HubState, config: &Path) -> Result<HubState, CliError> {
    state.with_config(config).map_err(|e| {
        let at = match (e.line, e.column) {
            (Some(line), Some(column)) => format!(" at line {line}, column {column}"),
            _ => String::new(),
        };
        CliError::Args(format!(
            "invalid hub config {}{at}: {}",
            config.display(),
            e.message
        ))
    })
}

pub(crate) fn run_hub(args: &[String]) -> Result<String, CliError> {
    let (rest, db, config) = split_path_flags(args)?;
    let words: Vec<&str> = rest.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["token", "create", flags @ ..] => {
            let machine_id = match flags {
                [] => None,
                ["--machine", id] => Some(*id),
                _ => {
                    return Err(CliError::Args(
                        "usage: tokonomi hub token create [--machine <id>] [--db <path>]".to_owned(),
                    ));
                }
            };
            let mut hub = open_hub(&db)?;
            if config.exists() {
                hub = load_config(hub, &config)?;
            }
            let issued = hub.create_join_token(machine_id)?;
            let expires = Timestamp::from_microsecond(issued.expires_at_us)
                .map_or_else(|_| issued.expires_at_us.to_string(), |t| t.to_string());
            Ok(format!(
                "Join token: {}\nExpires at: {expires}\nRun on the machine: {}\n",
                issued.join_token, issued.join_command
            ))
        }
        ["serve"] => {
            let hub = load_config(open_hub(&db)?, &config)?;
            tokonomi_hub::serve(hub)?;
            Ok(String::new())
        }
        ["machine", "revoke", machine_id] => {
            open_hub(&db)?.revoke_machine(machine_id)?;
            Ok(format!("Revoked machine {machine_id}\n"))
        }
        _ => Err(CliError::Args(
            "usage: tokonomi hub <serve | token create [--machine <id>] | machine revoke <id>> [--db <path>] [--config <path>]"
                .to_owned(),
        )),
    }
}
