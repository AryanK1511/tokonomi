use std::path::PathBuf;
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

fn split_db_flag(args: &[String]) -> Result<(Vec<String>, PathBuf), CliError> {
    let mut rest = Vec::new();
    let mut db = None;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--db" {
            db = Some(PathBuf::from(take_value(args, &mut i, "--db")?));
        } else {
            rest.push(args[i].clone());
        }
        i += 1;
    }
    Ok((rest, db.unwrap_or_else(default_hub_db_path)))
}

fn open_hub(db: &std::path::Path) -> Result<HubState, CliError> {
    let audit: AuditWriter = Arc::new(Mutex::new(std::io::stderr()));
    Ok(HubState::open(db, Arc::new(SystemClock), audit)?)
}

pub(crate) fn run_hub(args: &[String]) -> Result<String, CliError> {
    let (rest, db) = split_db_flag(args)?;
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
            let issued = open_hub(&db)?.create_join_token(machine_id)?;
            let expires = Timestamp::from_microsecond(issued.expires_at_us)
                .map_or_else(|_| issued.expires_at_us.to_string(), |t| t.to_string());
            Ok(format!(
                "Join token: {}\nExpires at: {expires}\nRun on the machine: tokonomi agent enroll <hub_url> {}\n",
                issued.join_token, issued.join_token
            ))
        }
        ["machine", "revoke", machine_id] => {
            open_hub(&db)?.revoke_machine(machine_id)?;
            Ok(format!("Revoked machine {machine_id}\n"))
        }
        _ => Err(CliError::Args(
            "usage: tokonomi hub <token create [--machine <id>] | machine revoke <id>> [--db <path>]"
                .to_owned(),
        )),
    }
}
