use std::ffi::OsString;
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use thiserror::Error;
use tokonomi_store::StoreError;

use crate::config::{ConfigError, default_config_path};
use crate::pricing_cache::{
    CatalogFetcher, CurlCatalogFetcher, PricingCacheError, default_pricing_cache_dir,
};
use tokonomi_agent::auth::AgentAuthError;

pub use crate::commands::agent::run_agent_with;
#[cfg(feature = "hub")]
pub use crate::commands::hub::{LocalCollectorFn, run_hub_with, serve_hub_with_collector};
pub use crate::report::breakdown::GroupBy;

#[derive(Debug, Error)]
pub enum CliError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    PricingCache(#[from] PricingCacheError),
    #[error(transparent)]
    AgentAuth(#[from] AgentAuthError),
    #[cfg(feature = "hub")]
    #[error(transparent)]
    Hub(#[from] tokonomi_hub::HubError),
    #[error("{0}")]
    Args(String),
}

pub(crate) fn next_value<'a>(
    it: &mut impl Iterator<Item = &'a String>,
    flag: &str,
) -> Result<String, CliError> {
    it.next()
        .cloned()
        .ok_or_else(|| CliError::Args(format!("missing value for {flag}")))
}

pub(crate) fn take_value(args: &[String], idx: &mut usize, flag: &str) -> Result<String, CliError> {
    *idx += 1;
    args.get(*idx)
        .cloned()
        .ok_or_else(|| CliError::Args(format!("missing value for {flag}")))
}

pub(crate) fn system_hostname() -> String {
    std::process::Command::new("hostname")
        .output()
        .ok()
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "unknown".to_owned())
}

pub fn run_cli_with_fetcher<I, T>(
    args: I,
    cache_dir: &Path,
    fetcher: &dyn CatalogFetcher,
    now: Timestamp,
) -> Result<String, CliError>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let strings: Vec<String> = args
        .into_iter()
        .map(|a| a.into().to_string_lossy().into_owned())
        .collect();

    let Some(subcommand) = strings.get(1).map(String::as_str) else {
        return Err(CliError::Args(
            "missing subcommand (expected `local`, `agent`, `account`, `pricing`, `dashboard`, or `hub`)".to_owned(),
        ));
    };

    let rest = &strings[2..];
    match subcommand {
        "local" | "agent" => ensure_default_config(rest, false)?,
        "dashboard" => ensure_default_config(rest, true)?,
        "hub" if rest.first().is_some_and(|a| a == "serve") => ensure_default_config(rest, true)?,
        _ => {}
    }

    match subcommand {
        "local" => crate::commands::local::run_local(&strings[2..], cache_dir, fetcher, now),
        "account" => crate::commands::account::run(&strings[2..]),
        "agent" => crate::commands::agent::run_agent(&strings[2..]),
        "pricing" => crate::commands::pricing::run_pricing(&strings[2..], cache_dir, fetcher, now),
        #[cfg(feature = "hub")]
        "hub" => crate::commands::hub::run_hub(&strings[2..]),
        #[cfg(feature = "hub")]
        "dashboard" => crate::commands::dashboard::run_dashboard(&strings[2..]),
        "-h" | "--help" | "help" => Ok(
            "Usage: tokonomi <local|agent|account|pricing|hub|dashboard> [OPTIONS]\n\nCommands:\n  local      Scan local tool logs and display usage & ROI summary\n  agent      Collect usage and sync it to a Hub (`agent enroll <hub_url> <join_token>`, `agent run`, `agent status`, `agent resync`, `agent install-service`)\n  account    Connect or disconnect a Billing Account (account connect|disconnect <id> [--config <path>], key on stdin)\n  pricing    Manage pricing catalogs (`tokonomi pricing update`)\n  hub        Manage the Hub (`hub serve`, `hub token create`, `hub machine list`, `hub machine revoke <id>`, `hub traces reindex`, `hub traces delete`, `hub install-service`)\n  dashboard  Serve the Hub dashboard over the local Tokonomi Store (`dashboard [--db <path>] [--config <path>]`)\n"
                .to_owned(),
        ),
        other => Err(CliError::Args(format!(
            "unknown subcommand `{other}` (expected `local`, `agent`, `account`, `pricing`, `dashboard`, or `hub`)"
        ))),
    }
}

fn ensure_default_config(args: &[String], fatal: bool) -> Result<(), CliError> {
    if args.iter().any(|a| a == "--config") {
        return Ok(());
    }
    let path = default_config_path();
    if path.exists() {
        return Ok(());
    }
    let home = crate::config::home_dir().unwrap_or_else(|| PathBuf::from("."));
    let contents = tokonomi_agent::init::initial_config_json(&home);
    match tokonomi_agent::init::create_config_no_clobber(&path, &contents) {
        Ok(tokonomi_agent::init::CreateOutcome::Created) => {
            eprintln!("tokonomi: created config at {}", path.display());
        }
        Ok(tokonomi_agent::init::CreateOutcome::AlreadyExists) => {}
        Err(e) if fatal => {
            return Err(CliError::Args(format!(
                "could not create config at {}: {e}",
                path.display()
            )));
        }
        Err(e) => eprintln!(
            "tokonomi: could not create config at {}: {e}",
            path.display()
        ),
    }
    Ok(())
}

pub fn run_cli<I, T>(args: I) -> Result<String, CliError>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let cache_dir = default_pricing_cache_dir();
    let fetcher = CurlCatalogFetcher;
    run_cli_with_fetcher(args, &cache_dir, &fetcher, Timestamp::now())
}
