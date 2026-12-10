use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use jiff::Timestamp;
use tokonomi_hub::{AuditWriter, HubState, SystemClock};

use crate::cli::{CliError, next_value};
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
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--db" => db = Some(PathBuf::from(next_value(&mut it, "--db")?)),
            "--config" => config = Some(PathBuf::from(next_value(&mut it, "--config")?)),
            _ => rest.push(arg.clone()),
        }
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
    state
        .with_config(config)
        .map_err(|e| CliError::Args(format!("invalid hub config {}: {e}", config.display())))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_hub_paths_live_under_home() {
        assert!(default_hub_db_path().ends_with(".local/share/tokonomi/hub.sqlite"));
        assert!(default_hub_config_path().ends_with(".config/tokonomi/hub.json"));
    }

    #[test]
    fn path_flags_are_split_from_subcommand_words() {
        let args: Vec<String> = ["token", "--db", "a.sqlite", "create", "--config", "h.json"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        let (rest, db, config) = split_path_flags(&args).unwrap();
        assert_eq!(rest, ["token", "create"]);
        assert_eq!(db, PathBuf::from("a.sqlite"));
        assert_eq!(config, PathBuf::from("h.json"));
        assert!(split_path_flags(&["--db".to_owned()]).is_err());
    }
}
