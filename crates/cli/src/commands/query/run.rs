use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};

use jiff::tz::TimeZone;
use serde_json::json;
use tokonomi_client::{
    ActivityFilter, AttributionDim, CurlQueryTransport, HubQueryClient, QueryClientError,
    QueryTransport, clear_query_credentials, default_query_credentials_path,
    load_query_credentials, normalize_hub_url, same_hub_origin, save_query_credentials,
};

use super::args::{
    ActivityFilterSpec, ConnectionOptions, QueryCommand, QueryOptions, SessionsFilterSpec,
    parse_query_args,
};
use super::output::{
    render_attribution, render_billing, render_integrations, render_machines, render_overview,
    render_progress, render_session_detail, render_sessions, render_subscriptions,
    render_trace_session,
};
use crate::cli::CliError;
use crate::config::{default_config_path, load_config};

pub(crate) fn run_query(args: &[String]) -> Result<String, CliError> {
    run_query_with_transport(args, CurlQueryTransport)
}

pub fn run_query_with_transport<T: QueryTransport>(
    args: &[String],
    transport: T,
) -> Result<String, CliError> {
    let options = parse_query_args(args)?;
    let creds_path = options
        .conn
        .credentials_path
        .clone()
        .unwrap_or_else(default_query_credentials_path);

    match options.command {
        QueryCommand::AuthSet { hub_url } => {
            let token = resolve_explicit_or_stdin_token(options.conn.token.as_deref())?;
            let saved = save_query_credentials(
                &creds_path,
                &hub_url,
                &token,
                options.conn.allow_insecure_http,
            )?;
            if options.json {
                let body = serde_json::to_string_pretty(&json!({
                    "configured": true,
                    "hub_url": saved.hub_url,
                    "credentials_path": creds_path.display().to_string(),
                }))
                .map_err(|e| CliError::Args(e.to_string()))?;
                Ok(format!("{body}\n"))
            } else {
                Ok(format!(
                    "Saved query credentials for {} at {}\n",
                    saved.hub_url,
                    creds_path.display()
                ))
            }
        }
        QueryCommand::AuthStatus => {
            let loaded = load_query_credentials(&creds_path)?;
            if options.json {
                let body = serde_json::to_string_pretty(&json!({
                    "configured": loaded.is_some(),
                    "hub_url": loaded.as_ref().map(|c| c.hub_url.as_str()),
                    "credentials_path": creds_path.display().to_string(),
                }))
                .map_err(|e| CliError::Args(e.to_string()))?;
                Ok(format!("{body}\n"))
            } else if let Some(creds) = loaded {
                Ok(format!(
                    "Configured Hub: {}\nCredentials: {}\n",
                    creds.hub_url,
                    creds_path.display()
                ))
            } else {
                Ok(format!(
                    "No query credentials configured at {}\n",
                    creds_path.display()
                ))
            }
        }
        QueryCommand::AuthClear => {
            let removed = clear_query_credentials(&creds_path)?;
            if options.json {
                let body = serde_json::to_string_pretty(&json!({
                    "removed": removed,
                    "credentials_path": creds_path.display().to_string(),
                }))
                .map_err(|e| CliError::Args(e.to_string()))?;
                Ok(format!("{body}\n"))
            } else if removed {
                Ok(format!(
                    "Removed query credentials at {}\n",
                    creds_path.display()
                ))
            } else {
                Ok(format!(
                    "No query credentials found at {}\n",
                    creds_path.display()
                ))
            }
        }
        command => execute_query(QueryOptions { command, ..options }, &creds_path, transport),
    }
}

fn resolve_activity_filter<T: QueryTransport>(
    client: &HubQueryClient<T>,
    spec: ActivityFilterSpec,
) -> Result<ActivityFilter, CliError> {
    let zone = if spec.has_calendar_bounds() {
        let probe = client.overview(&ActivityFilter {
            range: Some("24h".to_owned()),
            time_zone: spec.filter.time_zone.clone(),
            ..Default::default()
        })?;
        TimeZone::get(&probe.time_zone)
            .map_err(|_| CliError::Args(format!("invalid Hub time zone `{}`", probe.time_zone)))?
    } else {
        TimeZone::UTC
    };
    spec.resolve_with_zone(&zone)
}

fn resolve_sessions_filter<T: QueryTransport>(
    client: &HubQueryClient<T>,
    spec: SessionsFilterSpec,
) -> Result<tokonomi_client::SessionsFilter, CliError> {
    let zone = if spec.activity.has_calendar_bounds() {
        let probe = client.overview(&ActivityFilter {
            range: Some("24h".to_owned()),
            time_zone: spec.activity.filter.time_zone.clone(),
            ..Default::default()
        })?;
        TimeZone::get(&probe.time_zone)
            .map_err(|_| CliError::Args(format!("invalid Hub time zone `{}`", probe.time_zone)))?
    } else {
        TimeZone::UTC
    };
    spec.resolve_with_zone(&zone)
}

fn execute_query<T: QueryTransport>(
    options: QueryOptions,
    creds_path: &Path,
    transport: T,
) -> Result<String, CliError> {
    let (hub_url, token) = resolve_connection(&options.conn, creds_path)?;
    let client = HubQueryClient::with_transport(
        &hub_url,
        &token,
        options.conn.allow_insecure_http,
        transport,
    )?;

    match options.command {
        QueryCommand::Overview { filter } => {
            let filter = resolve_activity_filter(&client, filter)?;
            let report = client.overview(&filter)?;
            render_overview(&report, options.json)
        }
        QueryCommand::Usage { group_by, filter } => {
            let filter = resolve_activity_filter(&client, filter)?;
            let report = client.attribution(group_by, &filter)?;
            render_attribution(report, &options.pagination, options.json)
        }
        QueryCommand::Projects { filter, search } => {
            let filter = resolve_activity_filter(&client, filter)?;
            let mut report = client.attribution(AttributionDim::Project, &filter)?;
            if let Some(needle) = search.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let needle = needle.to_lowercase();
                report.rows.retain(|row| {
                    row.key.to_lowercase().contains(&needle)
                        || row.label.to_lowercase().contains(&needle)
                });
            }
            render_attribution(report, &options.pagination, options.json)
        }
        QueryCommand::Billing { filter } => {
            let filter = resolve_activity_filter(&client, filter)?;
            let report = client.billing(&filter)?;
            render_billing(&report, options.json)
        }
        QueryCommand::Sessions { filter } => {
            let filter = resolve_sessions_filter(&client, filter)?;
            let report = client.sessions(&filter)?;
            render_sessions(report, &options.pagination, options.json)
        }
        QueryCommand::SessionDetail {
            machine_id,
            session_id,
            tool,
        } => {
            let report = client.session_detail(&machine_id, &session_id, tool.as_deref())?;
            render_session_detail(report, &options.pagination, options.json)
        }
        QueryCommand::Machines { filter } => {
            let filter = resolve_activity_filter(&client, filter)?;
            let report = client.machines(&filter)?;
            render_machines(report, &options.pagination, options.json)
        }
        QueryCommand::Subscriptions => {
            render_subscriptions(client.subscriptions()?, &options.pagination, options.json)
        }
        QueryCommand::Progress => {
            let report = client.progress()?;
            render_progress(&report, options.json)
        }
        QueryCommand::Integrations => {
            let report = client.integrations()?;
            render_integrations(report, &options.pagination, options.json)
        }
        QueryCommand::TraceSearch { filter } => {
            let filter = resolve_sessions_filter(&client, filter)?;
            let report = client.search_traces(&filter)?;
            render_sessions(report, &options.pagination, options.json)
        }
        QueryCommand::TraceSession {
            machine_id,
            session_id,
            tool,
        } => {
            let report = client.trace_session(&machine_id, &session_id, tool.as_deref())?;
            render_trace_session(report, &options.pagination, options.json)
        }
        QueryCommand::AuthSet { .. } | QueryCommand::AuthStatus | QueryCommand::AuthClear => {
            Err(CliError::Args("unexpected auth command".to_owned()))
        }
    }
}

fn env_non_empty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

fn resolve_explicit_or_stdin_token(flag_token: Option<&str>) -> Result<String, CliError> {
    if let Some(token) = flag_token.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(token.to_owned());
    }
    if let Some(token) = env_non_empty("TOKONOMI_QUERY_TOKEN") {
        return Ok(token);
    }
    if !std::io::stdin().is_terminal() {
        let mut buf = String::new();
        std::io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| CliError::Args(format!("failed to read query token from stdin: {e}")))?;
        let trimmed = buf.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_owned());
        }
    }
    Err(CliError::Args(
        "missing query token; pass --token <tkq_...>, set TOKONOMI_QUERY_TOKEN, or pipe the token on stdin"
            .to_owned(),
    ))
}

fn discover_config_hub_url(config_path: Option<&PathBuf>) -> Option<String> {
    let default_path = default_config_path();
    let path = config_path.map(PathBuf::as_path).unwrap_or(&default_path);
    if !path.is_file() {
        return None;
    }
    let cfg = load_config(Some(path), &default_path).ok()?;
    let hub = cfg.hub_config();
    if !hub.server_url.trim().is_empty() {
        return normalize_hub_url(&hub.server_url).ok();
    }
    None
}

fn resolve_connection(
    conn: &ConnectionOptions,
    creds_path: &Path,
) -> Result<(String, String), CliError> {
    let explicit_hub = conn
        .hub_url
        .clone()
        .or_else(|| env_non_empty("TOKONOMI_HUB_URL"));
    let explicit_token = conn
        .token
        .clone()
        .or_else(|| env_non_empty("TOKONOMI_QUERY_TOKEN"));
    let stored = load_query_credentials(creds_path)?;

    match (explicit_hub, explicit_token, stored) {
        (Some(hub), Some(token), _) => Ok((hub, token)),
        (Some(hub), None, Some(creds)) => {
            let requested = normalize_hub_url(&hub)?;
            if !same_hub_origin(&creds.hub_url, &requested)? {
                return Err(QueryClientError::CredentialHubMismatch {
                    configured: creds.hub_url,
                    requested,
                }
                .into());
            }
            Ok((requested, creds.token))
        }
        (Some(_), None, None) => Err(QueryClientError::MissingCredentials(format!(
            "no query token found at {}; pass --token, set TOKONOMI_QUERY_TOKEN, or run `tokonomi query auth set <hub_url>`",
            creds_path.display()
        ))
        .into()),
        (None, Some(token), Some(creds)) => Ok((creds.hub_url, token)),
        (None, Some(token), None) => {
            let Some(hub) = discover_config_hub_url(conn.config_path.as_ref()) else {
                return Err(QueryClientError::MissingCredentials(
                    "no Hub URL configured; pass --hub <url>, set TOKONOMI_HUB_URL, or run `tokonomi query auth set <hub_url>`"
                        .to_owned(),
                )
                .into());
            };
            Ok((hub, token))
        }
        (None, None, Some(creds)) => Ok((creds.hub_url, creds.token)),
        (None, None, None) => Err(QueryClientError::MissingCredentials(format!(
            "no query credentials found at {}; create a token with `tokonomi hub query-token create` and store it with `tokonomi query auth set <hub_url>`",
            creds_path.display()
        ))
        .into()),
    }
}
