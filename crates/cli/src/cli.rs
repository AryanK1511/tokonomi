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
use tokonomi_agent::service::{ServiceInstaller, ServicePlatform};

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

pub(crate) fn installed_service(
    service: &str,
    path: &Path,
    platform: ServicePlatform,
    installer: &dyn ServiceInstaller,
) -> String {
    let mut message = format!("Installed {service} service at {}\n", path.display());
    if platform == ServicePlatform::LinuxSystemdUser
        && let Some(user) = installer.user_without_linger()
    {
        message.push_str(&format!(
            "Note: Linger=no. To start at boot and keep the service running after logout, run `loginctl enable-linger {user}`.\n"
        ));
    }
    message
}

fn command_help(command: &str, args: &[String]) -> Option<String> {
    let path = match args.split_last() {
        Some((flag, path)) if matches!(flag.as_str(), "--help" | "-h" | "help") => path,
        None if command == "agent" => &[],
        Some((flag, [])) if command == "agent" && flag == "--once" => &[],
        _ => return None,
    };
    let usage: &[&str] = match command {
        "skill" if path.is_empty() || matches!(path, [cmd] if cmd == "install") => {
            return Some(crate::commands::skill::HELP.into());
        }
        "agent" => &[
            "enroll <hub_url> <join_token> [--allow-insecure-http] [--force] [--hostname <name>]",
            "run [--once] [--config <path>] [--credentials <path>] [--allow-insecure-http]",
            "status [--json] [--config <path>] [--credentials <path>]",
            "resync [--config <path>]",
            "install-service [--config <path>] [--credentials <path>]",
        ],
        #[cfg(feature = "hub")]
        "hub" => &[
            "serve [--no-scan] [--db <path>] [--config <path>]",
            "setup-code [--db <path>] [--config <path>]",
            "reset-password [--db <path>] [--config <path>]",
            "token create [--machine <id>] [--db <path>] [--config <path>]",
            "machine list [--db <path>] [--config <path>]",
            "machine revoke <id> [--db <path>] [--config <path>]",
            "traces reindex [--db <path>] [--config <path>]",
            "traces delete <--machine <id> | --project <project> | --session <machine_id> <tool> <session_id>> [--db <path>] [--config <path>]",
            "install-service [--no-scan] [--db <path>] [--config <path>]",
        ],
        "local" if path.is_empty() => &[
            "[--config <path>] [--no-scan] [--json] [--by <tool|model|subagent|day>]\n  [--since <date>] [--until <date>] [--month <YYYY-MM>] [--tool <id>] [--model <name>]\n  [--subagents-only | --exclude-subagents]

Examples:
  tokonomi local --no-scan --json --by model --month 2026-06
  tokonomi local --no-scan --json --by day --since 2026-06-01 --until 2026-06-07

Reports cover local activity across projects. Filters apply after scanning all
configured sources. --no-scan uses stored events, but can still initialize
config and storage and refresh pricing. Zero matches may mean stale data.
Date-only bounds include both dates in UTC. --month and day groups use time_zone.

JSON: total_token_count is the overall count. Compare breakdowns by key and
total_tokens. total_cost_usd is an API estimate. Check pricing_status,
unpriced_models, missing_tokens and auto_review_estimates for gaps or estimates.
actual_spend_usd contains separate tool-reported charges (null if unavailable).",
        ],
        "pricing" => &["update"],
        _ => return None,
    };
    let mut lines = usage.iter().filter(|line| {
        let mut words = line.split_whitespace();
        path.iter().all(|part| words.next() == Some(part.as_str()))
    });
    let mut help = format!("Usage: tokonomi {command} {}\n", lines.next()?);
    for line in lines {
        help.push_str(&format!("       tokonomi {command} {line}\n"));
    }
    Some(help)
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
            "missing subcommand (expected `local`, `skill`, `agent`, `pricing`, or `hub`)"
                .to_owned(),
        ));
    };

    let rest = &strings[2..];
    if let Some(help) = command_help(subcommand, rest) {
        return Ok(help);
    }
    match subcommand {
        "local" | "agent" => ensure_default_config(rest, false)?,
        "hub" if rest.first().is_some_and(|a| a == "serve") => ensure_default_config(rest, true)?,
        _ => {}
    }

    match subcommand {
        "--version" | "upgrade" | "uninstall" => crate::release::maintenance(subcommand, rest).map_err(CliError::Args),
        "skill" => crate::commands::skill::run_skill(rest),
        "local" => crate::commands::local::run_local(&strings[2..], cache_dir, fetcher, now),
        "agent" => crate::commands::agent::run_agent(&strings[2..]),
        "pricing" => crate::commands::pricing::run_pricing(&strings[2..], cache_dir, fetcher, now),
        #[cfg(feature = "hub")]
        "hub" => crate::commands::hub::run_hub(&strings[2..]),
        "-h" | "--help" | "help" => Ok(
            "Usage: tokonomi <local|skill|agent|pricing|hub> [OPTIONS]\n\nCommands:\n  --version  Show the installed version and source commit\n  upgrade [stable|rc|<label>]  Upgrade this installation\n  uninstall [--purge]  Remove this installation, optionally deleting local data\n  local      Scan local tool logs and display usage and reported charges\n  skill install  Install the reporting skill for coding tools (see tokonomi skill --help)\n  agent      Collect usage and sync it to a Hub (`agent enroll <hub_url> <join_token>`, `agent run`, `agent status`, `agent resync`, `agent install-service`)\n  pricing    Manage pricing catalogs (`tokonomi pricing update`)\n  hub        Manage the Hub (`hub serve [--no-scan]`, `hub setup-code`, `hub reset-password`, `hub token create`, `hub machine list`, `hub machine revoke <id>`, `hub traces reindex`, `hub traces delete`, `hub install-service [--no-scan]`)\n"
                .to_owned(),
        ),
        other => Err(CliError::Args(format!(
            "unknown subcommand `{other}` (expected `local`, `skill`, `agent`, `pricing`, or `hub`)"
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

#[cfg(test)]
mod tests {
    use super::*;

    // Covers: R-POL-10, R-AGNT-25
    #[test]
    fn only_linux_service_installation_suggests_linger() {
        use tokonomi_agent::service::{ServiceError, ServiceSpec};
        struct Installer;
        impl ServiceInstaller for Installer {
            fn install(
                &self,
                _: ServicePlatform,
                _: &ServiceSpec,
            ) -> Result<PathBuf, ServiceError> {
                Err(ServiceError::UnsupportedPlatform)
            }

            fn user_without_linger(&self) -> Option<String> {
                Some("alice".into())
            }
        }
        for service in ["agent", "hub"] {
            let message =
                |platform| installed_service(service, Path::new("unit"), platform, &Installer);
            assert!(
                message(ServicePlatform::LinuxSystemdUser).contains("loginctl enable-linger alice")
            );
            assert!(!message(ServicePlatform::MacOsLaunchd).contains("loginctl"));
        }
    }

    // Covers: R-POL-11, R-REL-11
    #[test]
    fn help_lists_only_matching_commands() -> Result<(), CliError> {
        for flag in ["--help", "-h", "help"] {
            for (cmd, example) in [
                ("local", "--no-scan"),
                ("pricing", "update"),
                ("agent", "run"),
            ] {
                let help = run_cli(["tokonomi", cmd, flag])?;
                assert!(help.starts_with(&format!("Usage: tokonomi {cmd} ")));
                assert!(help.contains(example));
            }
            let run = run_cli(["tokonomi", "agent", "run", flag])?;
            assert!(run.contains("agent run [--once]") && !run.contains("status"));
            #[cfg(feature = "hub")]
            {
                let hub = run_cli(["tokonomi", "hub", flag])?;
                for cmd in [
                    "serve",
                    "token create",
                    "machine list",
                    "machine revoke",
                    "traces reindex",
                    "traces delete",
                    "install-service",
                ] {
                    assert!(hub.contains(cmd));
                }
                let serve = run_cli(["tokonomi", "hub", "serve", flag])?;
                assert!(serve.contains("hub serve [--no-scan]") && !serve.contains("token"));
            }
        }
        assert!(command_help("local", &["--model".into(), "help".into()]).is_none());
        Ok(())
    }

    #[test]
    fn agent_without_a_subcommand_shows_usage() -> Result<(), CliError> {
        let help = run_cli(["tokonomi", "agent", "--help"])?;
        for cmd in ["enroll", "run", "status", "resync", "install-service"] {
            assert!(help.contains(cmd));
        }
        assert_eq!(run_cli(["tokonomi", "agent"])?, help);
        assert_eq!(run_cli(["tokonomi", "agent", "--once"])?, help);
        Ok(())
    }
}
