use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use jiff::Timestamp;
use tokonomi_agent::service::{
    HubServiceSpec, OsServiceInstaller, ServiceInstaller, ServicePlatform,
};
use tokonomi_hub::{AuditWriter, HubState, SystemClock, TraceDeletion};

use crate::cli::{CliError, next_value};
use crate::config::{configured_db_path, default_config_path, home_dir, resolve_hub_db_path};
use tokonomi_store::unified::peek_local_machine_id;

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

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum StoreMode {
    Legacy,
    Unified,
}

struct HubArgs {
    rest: Vec<String>,
    db: PathBuf,
    config: PathBuf,
    mode: StoreMode,
}

type PathFlags = (Vec<String>, Option<PathBuf>, Option<PathBuf>);

fn split_path_flags(args: &[String]) -> Result<PathFlags, CliError> {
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
    Ok((rest, db, config))
}

fn is_unified_store(db: &Path) -> bool {
    peek_local_machine_id(db).ok().flatten().is_some()
}

/// Uses the unified store when `--db` points at one, or when no `--db` is given and no legacy
/// `hub.sqlite` exists; an explicit new or legacy path keeps the legacy Hub Store.
fn resolve_hub_args(args: &[String]) -> Result<HubArgs, CliError> {
    let (rest, db, config) = split_path_flags(args)?;
    let (db, mode) = match db {
        Some(db) if is_unified_store(&db) => (db, StoreMode::Unified),
        Some(db) => (db, StoreMode::Legacy),
        None if default_hub_db_path().exists() => (default_hub_db_path(), StoreMode::Legacy),
        None => (
            resolve_hub_db_path(
                None,
                configured_db_path(config.as_deref()).as_deref(),
                &home_dir().unwrap_or_else(|| PathBuf::from(".")),
            ),
            StoreMode::Unified,
        ),
    };
    let config = config.unwrap_or_else(|| match mode {
        StoreMode::Legacy => default_hub_config_path(),
        StoreMode::Unified => default_config_path(),
    });
    Ok(HubArgs {
        rest,
        db,
        config,
        mode,
    })
}

fn open_hub(db: &Path, mode: StoreMode) -> Result<HubState, CliError> {
    let audit: AuditWriter = Arc::new(Mutex::new(std::io::stderr()));
    Ok(match mode {
        StoreMode::Legacy => HubState::open(db, Arc::new(SystemClock), audit)?,
        StoreMode::Unified => HubState::open_unified(db, Arc::new(SystemClock), audit)?,
    })
}

fn load_config(state: HubState, config: &Path, mode: StoreMode) -> Result<HubState, CliError> {
    let loaded = match mode {
        StoreMode::Legacy => state.with_config(config),
        StoreMode::Unified => state.with_tokonomi_config(config),
    };
    loaded.map_err(|e| CliError::Args(format!("invalid config {}: {e}", config.display())))
}

pub(crate) fn run_dashboard(args: &[String]) -> Result<String, CliError> {
    let (rest, db, config) = split_path_flags(args)?;
    if !rest.is_empty() {
        return Err(CliError::Args(format!(
            "unknown argument for `tokonomi dashboard`: {} (usage: tokonomi dashboard [--db <path>] [--config <path>])",
            rest.join(" ")
        )));
    }
    let db = db.unwrap_or_else(|| {
        resolve_hub_db_path(
            None,
            configured_db_path(config.as_deref()).as_deref(),
            &home_dir().unwrap_or_else(|| PathBuf::from(".")),
        )
    });
    let config = config.unwrap_or_else(default_config_path);
    let hub = load_config(
        open_hub(&db, StoreMode::Unified)?,
        &config,
        StoreMode::Unified,
    )?;
    tokonomi_hub::serve(hub)?;
    Ok(String::new())
}

pub(crate) fn run_hub(args: &[String]) -> Result<String, CliError> {
    let home = home_dir().unwrap_or_else(|| PathBuf::from("."));
    run_hub_with(args, &OsServiceInstaller::new(home))
}

pub(crate) fn run_hub_with(
    args: &[String],
    installer: &dyn ServiceInstaller,
) -> Result<String, CliError> {
    let HubArgs {
        rest,
        db,
        config,
        mode,
    } = resolve_hub_args(args)?;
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
            let mut hub = open_hub(&db, mode)?;
            if config.exists() {
                hub = load_config(hub, &config, mode)?;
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
            let hub = load_config(open_hub(&db, mode)?, &config, mode)?;
            tokonomi_hub::serve(hub)?;
            Ok(String::new())
        }
        ["machine", "list"] => {
            let mut out = String::new();
            for m in open_hub(&db, mode)?.list_machines()? {
                let status = if m.revoked_at_us.is_some() {
                    "revoked"
                } else {
                    "active"
                };
                out.push_str(&format!("{}\t{}\t{status}\n", m.machine_id, m.hostname));
            }
            Ok(out)
        }
        ["traces", "reindex"] => {
            let report = open_hub(&db, mode)?.reindex_traces()?;
            let mut out = format!(
                "Reindexed {} trace chunks ({} skipped)\n",
                report.indexed, report.skipped
            );
            for warning in report.warnings {
                out.push_str(&format!("warning: {warning}\n"));
            }
            Ok(out)
        }
        ["traces", "delete", target @ ..] => {
            let target = match target {
                ["--machine", id] => TraceDeletion::Machine {
                    machine_id: (*id).to_owned(),
                },
                ["--project", project] => TraceDeletion::Project {
                    project: (*project).to_owned(),
                },
                ["--session", machine_id, tool, session_id] => TraceDeletion::Session {
                    machine_id: (*machine_id).to_owned(),
                    tool: tool
                        .parse()
                        .map_err(|_| CliError::Args(format!("unknown tool `{tool}`")))?,
                    session_id: (*session_id).to_owned(),
                },
                _ => {
                    return Err(CliError::Args(
                        "usage: tokonomi hub traces delete <--machine <id> | --project <project> | --session <machine_id> <tool> <session_id>>".to_owned(),
                    ));
                }
            };
            let report = open_hub(&db, mode)?.delete_traces(&target)?;
            Ok(format!("Deleted {} trace chunks\n", report.chunks_deleted))
        }
        ["machine", "revoke", machine_id] => {
            open_hub(&db, mode)?.revoke_machine(machine_id)?;
            Ok(format!("Revoked machine {machine_id}\n"))
        }
        ["install-service"] => {
            let platform = ServicePlatform::current().ok_or_else(|| {
                CliError::Args(
                    "background service installation is unsupported on this platform".to_owned(),
                )
            })?;
            let spec = HubServiceSpec {
                binary_path: std::env::current_exe().unwrap_or_else(|_| PathBuf::from("tokonomi")),
                config_path: Some(config),
                db_path: Some(db),
                log_dir: home_dir()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join(".local/state/tokonomi/logs"),
            };
            let path = installer
                .install_hub(platform, &spec)
                .map_err(|e| CliError::Args(e.to_string()))?;
            Ok(format!("Installed hub service at {}\n", path.display()))
        }
        _ => Err(CliError::Args(
            "usage: tokonomi hub <serve | token create [--machine <id>] | machine <list | revoke <id>> | traces <reindex | delete ...> | install-service> [--db <path>] [--config <path>]"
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
        let resolved = resolve_hub_args(&args).unwrap();
        assert_eq!(resolved.rest, ["token", "create"]);
        assert_eq!(resolved.db, PathBuf::from("a.sqlite"));
        assert_eq!(resolved.config, PathBuf::from("h.json"));
        assert_eq!(resolved.mode, StoreMode::Legacy);
        assert!(split_path_flags(&["--db".to_owned()]).is_err());
    }

    #[test]
    fn unified_store_paths_select_unified_mode_and_config() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = dir.path().join("tokonomi.sqlite");
        tokonomi_store::unified::TokonomiStore::open(&db).unwrap();
        let args = vec![
            "serve".to_owned(),
            "--db".to_owned(),
            db.display().to_string(),
        ];
        let resolved = resolve_hub_args(&args).unwrap();
        assert_eq!(resolved.mode, StoreMode::Unified);
        assert!(resolved.config.ends_with(".config/tokonomi/config.json"));
    }
}
