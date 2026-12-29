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
pub use crate::commands::query::run_query_with_transport;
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
    #[error(transparent)]
    QueryClient(#[from] tokonomi_client::QueryClientError),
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
            "query-token create [--label <name>] [--traces] [--db <path>] [--config <path>]",
            "query-token list [--db <path>] [--config <path>]",
            "query-token revoke <id> [--db <path>] [--config <path>]",
            "machine list [--db <path>] [--config <path>]",
            "machine revoke <id> [--db <path>] [--config <path>]",
            "traces reindex [--db <path>] [--config <path>]",
            "traces delete <--machine <id> | --project <project> | --session <machine_id> <tool> <session_id>> [--db <path>] [--config <path>]",
            "install-service [--no-scan] [--db <path>] [--config <path>]",
        ],
        "query" => &[
            "auth set <hub_url> [--token <tkq_...>] [--credentials <path>] [--allow-insecure-http] [--json]",
            "auth status [--credentials <path>] [--json]",
            "auth clear [--credentials <path>] [--json]",
            "overview [--range <24h|7d|30d|90d|all> | --since <ts|date> --until <ts|date>] [--interval <auto|minute|hour|day|week|month>] [--time-zone <IANA>] [--tool <id>] [--machine <id>] [--project <key>] [--model <name>] [--provider <name>] [--subagents <all|only|exclude>] [--json]",
            "usage [--by <project|machine|tool|model|provider|subagent|day>] [activity filters] [--limit <N>] [--offset <N>] [--json]",
            "projects [--search <text>] [activity filters] [--limit <N>] [--offset <N>] [--json]",
            "billing [activity filters] [--json]",
            "sessions [--search <text>] [--measure <tokens|cost>] [--bucket-start-us <us>] [activity filters] [--limit <N>] [--offset <N>] [--json]",
            "session <machine_id> <session_id> [--tool <id>] [--limit <N>] [--offset <N>] [--json]",
            "machines [activity filters] [--limit <N>] [--offset <N>] [--json]",
            "progress [--json]",
            "subscriptions [--limit <N>] [--offset <N>] [--json]",
            "integrations [--limit <N>] [--offset <N>] [--json]",
            "traces --search <text> [activity filters] [--measure <tokens|cost>] [--bucket-start-us <us>] [--limit <N>] [--offset <N>] [--json]",
            "traces <machine_id> <session_id> [--tool <id>] [--limit <N>] [--offset <N>] [--json]",
        ],
        "local" if path.is_empty() => return Some(crate::commands::local::HELP.into()),
        "integrations" => &[
            "claude enable-usage [--chain] [--config <path>]",
            "claude refresh [--config <path>]  Send one short Haiku request using your subscription",
            "claude disable-usage",
            "claude status",
            "profile <claude_code|codex> <0-99> [--sync] [--config <path>]",
        ],
        "claude-statusline" => &["[--forward] [--config <path>]"],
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
            "missing subcommand (expected `local`, `skill`, `query`, `agent`, `pricing`, or `hub`)"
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
        "query" => crate::commands::query::run_query(&strings[2..]),
        "integrations" => crate::commands::plans::run(rest, now),
        "claude-statusline" => crate::commands::statusline::record(rest, now),
        "agent" => crate::commands::agent::run_agent(&strings[2..]),
        "pricing" => crate::commands::pricing::run_pricing(&strings[2..], cache_dir, fetcher, now),
        #[cfg(feature = "hub")]
        "hub" => crate::commands::hub::run_hub(&strings[2..]),
        "-h" | "--help" | "help" => Ok(
            "Usage: tokonomi <local|skill|query|agent|pricing|hub> [OPTIONS]\n\nCommands:\n  --version  Show the installed version and source commit\n  upgrade [stable|rc|<label>]  Upgrade this installation\n  uninstall [--purge]  Remove this installation, optionally deleting local data\n  local      Scan local tool logs and display usage and reported charges\n  integrations  Manage Claude Code plan tracking and account profiles\n  claude-statusline  Record Claude Code plan usage from status line JSON on stdin\n  skill install  Install the reporting skill for coding tools (see tokonomi skill --help)\n  query      Query a local or remote Hub read-only (`overview`, `usage`, `projects`, `billing`, `sessions`, `session`, `machines`, `progress`, `subscriptions`, `integrations`, `traces`, `auth`)\n  agent      Collect usage and sync it to a Hub (`agent enroll <hub_url> <join_token>`, `agent run`, `agent status`, `agent resync`, `agent install-service`)\n  pricing    Manage pricing catalogs (`tokonomi pricing update`)\n  hub        Manage the Hub (`hub serve [--no-scan]`, `hub setup-code`, `hub reset-password`, `hub token create`, `hub query-token`, `hub machine list`, `hub machine revoke <id>`, `hub traces reindex`, `hub traces delete`, `hub install-service [--no-scan]`)\n"
                .to_owned(),
        ),
        other => Err(CliError::Args(format!(
            "unknown subcommand `{other}` (expected `local`, `skill`, `query`, `agent`, `pricing`, or `hub`)"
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
            let skill = run_cli(["tokonomi", "skill", flag])?;
            assert_eq!(skill, run_cli(["tokonomi", "skill", "install", flag])?);
            assert!(run_cli(["tokonomi", "skill", "unknown", flag]).is_err());
            let run = run_cli(["tokonomi", "agent", "run", flag])?;
            assert!(run.contains("agent run [--once]") && !run.contains("status"));
            #[cfg(feature = "hub")]
            {
                let hub = run_cli(["tokonomi", "hub", flag])?;
                for cmd in [
                    "serve",
                    "token create",
                    "query-token",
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
        let local = run_cli(["tokonomi", "local", "--help"])?;
        assert!(local.contains("--json [--top <N>]"));
        // The first usage placeholder must not be treated as a subcommand.
        assert!(command_help("local", &["[--config".into(), "help".into()]).is_none());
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

#[test]
fn plan_commands_have_discoverable_help() {
    for (cmd, expected) in [
        ("integrations", "claude refresh"),
        ("claude-statusline", "--forward"),
    ] {
        assert!(
            command_help(cmd, &["--help".into()]).is_some_and(|usage| usage.contains(expected))
        );
    }
}
