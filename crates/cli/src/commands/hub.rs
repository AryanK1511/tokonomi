use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jiff::Timestamp;
use tokonomi_agent::service::{
    HubServiceSpec, OsServiceInstaller, ServiceInstaller, ServicePlatform,
};
use tokonomi_agent::watcher::ShutdownSignal;
use tokonomi_hub::{AuditWriter, HubState, SystemClock, TraceDeletion};

use crate::cli::{CliError, next_value};
use crate::config::{configured_db_path, default_config_path, home_dir, resolve_hub_db_path};
use crate::pricing_cache::{
    CatalogFetcher, CurlCatalogFetcher, FetchOutcome, PricingRefresh, default_pricing_cache_dir,
};

pub type LocalCollectorFn = Box<dyn FnOnce(ShutdownSignal) -> Result<(), CliError> + Send>;

pub fn serve_hub_with_collector(
    hub: HubState,
    collector: Option<LocalCollectorFn>,
    shutdown: ShutdownSignal,
    stderr: Arc<Mutex<dyn std::io::Write + Send>>,
) -> Result<(), CliError> {
    shutdown
        .register_os_signals()
        .map_err(|e| CliError::Args(e.to_string()))?;
    let signal = shutdown.clone();
    let mut worker = None;
    let setup = hub.clone();
    let on_bound = || {
        if interactive() && matches!(setup.has_owner(), Ok(false)) {
            match setup.issue_setup_code() {
                Ok(code) => eprintln!("Setup Code (expires in 15 minutes): {code}"),
                Err(_) => eprintln!("Unable to issue a Setup Code. Run tokonomi hub setup-code."),
            }
        }
        let Some(collect) = collector else { return };
        let stop = shutdown.clone();
        let errors = stderr.clone();
        match std::thread::Builder::new()
            .name("local-collection".into())
            .spawn(move || {
                let result = collect(stop);
                if let Err(err) = result
                    && let Ok(mut writer) = errors.lock()
                {
                    let _ = writeln!(writer, "warning: local collection stopped: {err}");
                }
            }) {
            Ok(handle) => worker = Some(handle),
            Err(err) => {
                if let Ok(mut writer) = stderr.lock() {
                    let _ = writeln!(writer, "warning: cannot start local collection: {err}");
                }
            }
        }
    };
    let result = tokonomi_hub::serve_with_startup(hub, on_bound, move || signal.is_triggered());
    shutdown.trigger();
    if let Some(handle) = worker
        && handle.join().is_err()
    {
        return Err(CliError::Args("local collection thread panicked".into()));
    }
    result.map_err(CliError::Hub)
}

struct HubArgs {
    rest: Vec<String>,
    db: PathBuf,
    config: PathBuf,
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

fn setup_allowed(no_scan: bool, local: bool, config: &Path, db: &Path, bind: &str) -> bool {
    !no_scan
        && local
        && config == default_config_path()
        && db == default_db(None)
        && bind
            .parse::<std::net::SocketAddr>()
            .is_ok_and(|addr| addr.ip().is_loopback())
}

fn default_db(config: Option<&Path>) -> PathBuf {
    resolve_hub_db_path(
        None,
        configured_db_path(config).as_deref(),
        &home_dir().unwrap_or_else(|| PathBuf::from(".")),
    )
}

fn resolve_hub_args(args: &[String]) -> Result<HubArgs, CliError> {
    let (rest, db, config) = split_path_flags(args)?;
    let db = db.unwrap_or_else(|| default_db(config.as_deref()));
    let config = config.unwrap_or_else(default_config_path);
    Ok(HubArgs { rest, db, config })
}

fn open_hub(db: &Path) -> Result<HubState, CliError> {
    let audit: AuditWriter = Arc::new(Mutex::new(std::io::stderr()));
    Ok(HubState::open(db, Arc::new(SystemClock), audit)?)
}

fn load_config(state: HubState, config: &Path) -> Result<HubState, CliError> {
    state
        .with_config(config)
        .map_err(|e| CliError::Args(format!("invalid config {}: {e}", config.display())))
}

struct HubCatalogFetcher {
    shutdown: ShutdownSignal,
}

impl CatalogFetcher for HubCatalogFetcher {
    fn fetch(&self, url: &str, etag: Option<&str>, timeout: Duration) -> FetchOutcome {
        let result = CurlCatalogFetcher.fetch(url, etag, timeout);
        // A download can finish after SIGTERM. Skip parsing and caching it during shutdown.
        if self.shutdown.is_triggered() {
            FetchOutcome::Failed("Hub shutting down".into())
        } else {
            result
        }
    }
}

fn serve_with_pricing(hub: HubState, collector: Option<LocalCollectorFn>) -> Result<(), CliError> {
    let mut pricing = PricingRefresh::load(&default_pricing_cache_dir());
    hub.set_price_catalog(pricing.catalog());
    let state = hub.clone();
    let signal = ShutdownSignal::new();
    let fetcher = HubCatalogFetcher {
        shutdown: signal.clone(),
    };
    let (stop, shutdown) = std::sync::mpsc::channel::<()>();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            while !fetcher.shutdown.is_triggered() {
                let started = Timestamp::now();
                let delay = pricing.refresh_due(started, &fetcher);
                if fetcher.shutdown.is_triggered() {
                    return;
                }
                state.set_price_catalog(pricing.catalog());
                loop {
                    let elapsed = Duration::try_from(Timestamp::now() - started).unwrap_or(delay);
                    let wait = delay.saturating_sub(elapsed);
                    if wait.is_zero() {
                        break;
                    }
                    if !matches!(
                        shutdown.recv_timeout(wait.min(Duration::from_secs(60))),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    ) {
                        return;
                    }
                }
            }
        });
        let result = serve_hub_with_collector(
            hub,
            collector,
            signal,
            Arc::new(Mutex::new(std::io::stderr())),
        );
        drop(stop);
        result
    })
}

fn interactive() -> bool {
    std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
}

fn prompt(label: &str) -> Result<String, CliError> {
    rpassword::prompt_password(label).map_err(|_| CliError::Args("Could not read password".into()))
}

pub(crate) fn run_hub(args: &[String]) -> Result<String, CliError> {
    let home = home_dir().unwrap_or_else(|| PathBuf::from("."));
    run_hub_with(args, &OsServiceInstaller::new(home))
}

pub fn run_hub_with(args: &[String], installer: &dyn ServiceInstaller) -> Result<String, CliError> {
    let HubArgs { rest, db, config } = resolve_hub_args(args)?;
    let words: Vec<&str> = rest.iter().map(String::as_str).collect();
    let no_scan = words.contains(&"--no-scan");
    match words.as_slice() {
        ["setup-code"] | ["reset-password"] if !interactive() => {
            Err(CliError::Args("Run this command in an interactive terminal on the Hub host".into()))
        }
        ["setup-code"] => {
            let code = open_hub(&db)?.issue_setup_code()?;
            eprintln!("Setup Code (expires in 15 minutes): {code}");
            Ok(String::new())
        }
        ["reset-password"] => {
            let hub = open_hub(&db)?;
            if !hub.has_owner()? {
                return Err(CliError::Args("Set up the Hub Owner first".into()));
            }
            let password = prompt("New password: ")?;
            if password != prompt("Confirm new password: ")? {
                return Err(CliError::Args("Passwords do not match".into()));
            }
            hub.reset_password(&password)?;
            Ok("Password reset. All browsers have been signed out.\n".into())
        }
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
        ["query-token", "create", flags @ ..] => {
            let mut label: Option<&str> = None;
            let mut allow_traces = false;
            let mut idx = 0;
            while idx < flags.len() {
                match flags[idx] {
                    "--traces" => allow_traces = true,
                    "--label" => {
                        idx += 1;
                        let Some(val) = flags.get(idx) else {
                            return Err(CliError::Args("missing value for --label".to_owned()));
                        };
                        label = Some(*val);
                    }
                    _ => {
                        return Err(CliError::Args(
                            "usage: tokonomi hub query-token create [--label <name>] [--traces] [--db <path>] [--config <path>]"
                                .to_owned(),
                        ));
                    }
                }
                idx += 1;
            }
            let issued = open_hub(&db)?.create_query_token(label, allow_traces)?;
            Ok(format!(
                "Query token ID: {}\nLabel: {}\nScope: {}\nQuery token: {}\n",
                issued.token_id,
                issued.label,
                issued.scope.as_str(),
                issued.token
            ))
        }
        ["query-token", "list"] => {
            let mut out = String::new();
            for row in open_hub(&db)?.list_query_tokens()? {
                let status = if row.revoked_at_us.is_some() {
                    "revoked"
                } else {
                    "active"
                };
                out.push_str(&format!(
                    "{}\t{}\t{}\t{status}\n",
                    row.token_id,
                    row.label,
                    row.scope.as_str()
                ));
            }
            Ok(out)
        }
        ["query-token", "revoke", token_id] => {
            if !open_hub(&db)?.revoke_query_token(token_id)? {
                return Err(CliError::Args(format!("unknown query token `{token_id}`")));
            }
            Ok(format!("Revoked query token {token_id}\n"))
        }
        ["serve"] | ["serve", "--no-scan"] => {
            let mut hub = load_config(open_hub(&db)?, &config)?;
            if setup_allowed(no_scan,hub.local_collection_enabled(),&config,&db,&hub.bind_addr()) {
                hub = hub.with_claude_setup(super::plans::local_setup);
            }
            let collector: Option<LocalCollectorFn> = if !no_scan && hub.local_collection_enabled() {
                let local=hub.clone();
                let archive=std::sync::Arc::new(tokonomi_core::blob::LocalFsBlobStore::new(db.parent().unwrap_or(std::path::Path::new("."))));
                Some(Box::new(move |stop| super::agent::collect_local_with_archive(config, db, stop,archive,local)))
            } else {
                None
            };
            serve_with_pricing(hub, collector)?;
            Ok(String::new())
        }
        ["machine", "list"] => {
            let mut out = String::new();
            for m in open_hub(&db)?.list_machines()? {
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
            let report = open_hub(&db)?.reindex_traces()?;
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
                    tool: tokonomi_integrations::registry::tool_filter(tool)
                        .filter(|id| tokonomi_integrations::registry::trace_format(*id).is_some())
                        .ok_or_else(|| CliError::Args(format!("unknown tool `{tool}`")))?,
                    session_id: (*session_id).to_owned(),
                },
                _ => {
                    return Err(CliError::Args(
                        "usage: tokonomi hub traces delete <--machine <id> | --project <project> | --session <machine_id> <tool> <session_id>>".to_owned(),
                    ));
                }
            };
            let report = open_hub(&db)?.delete_traces(&target)?;
            Ok(format!("Deleted {} trace chunks\n", report.chunks_deleted))
        }
        ["machine", "revoke", machine_id] => {
            open_hub(&db)?.revoke_machine(machine_id)?;
            Ok(format!("Revoked machine {machine_id}\n"))
        }
        ["install-service"] | ["install-service", "--no-scan"] => {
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
                no_scan,
            };
            let path = installer
                .install_hub(platform, &spec)
                .map_err(|e| CliError::Args(e.to_string()))?;
            Ok(crate::cli::installed_service("hub", &path, platform, installer))
        }
        _ => Err(CliError::Args(
            "usage: tokonomi hub <serve [--no-scan] | setup-code | reset-password | token create [--machine <id>] | query-token <create [--label <name>] [--traces] | list | revoke <id>> | machine <list | revoke <id>> | traces <reindex | delete ...> | install-service [--no-scan]> [--db <path>] [--config <path>]"
                .to_owned(),
        )),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn setup_requires_local_default_collector() {
        let cfg = super::default_config_path();
        let db = super::default_db(None);
        let bind = "127.0.0.1:7743";
        let allowed = super::setup_allowed;
        assert!(allowed(false, true, &cfg, &db, bind));
        assert!(!allowed(true, true, &cfg, &db, bind));
        assert!(!allowed(false, false, &cfg, &db, bind));
        assert!(!allowed(
            false,
            true,
            &cfg.with_extension("other"),
            &db,
            bind
        ));
        assert!(!allowed(
            false,
            true,
            &cfg,
            &db.with_extension("other"),
            bind
        ));
        assert!(!allowed(false, true, &cfg, &db, "0.0.0.0:7743"));
    }

    use super::*;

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
        assert!(split_path_flags(&["--db".to_owned()]).is_err());
    }

    #[test]
    fn omitted_config_defaults_to_the_tokonomi_config() {
        let args = vec!["serve".to_owned(), "--db".to_owned(), "a.sqlite".to_owned()];
        let resolved = resolve_hub_args(&args).unwrap();
        assert!(resolved.config.ends_with(".config/tokonomi/config.json"));
    }
}
