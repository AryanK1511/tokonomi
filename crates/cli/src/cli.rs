use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use jiff::Timestamp;
use jiff::civil::{Date, Time};
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokonomi_core::config::resolve_plan_prices;
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent};
use tokonomi_core::pricing::{
    PriceCatalog, PricingConfig, bundled_price_catalog, compute_roi_bps,
    format_usd_from_nanodollars, price_events,
};
use tokonomi_store::error::StoreError;
use tokonomi_store::store::{QueryFilter, SubagentFilter};
use tokonomi_store::unified::{TokonomiStore, peek_local_machine_id};

use crate::agent_auth::{
    AgentAuthError, CurlHubTransport, EnrollOptions, HubTransport, default_credentials_path,
    enroll_with_local_machine_id,
};
use crate::config::{ConfigError, default_config_path, default_db_path, load_config};
use crate::pricing_cache::{
    CatalogEndpoints, CatalogFetcher, CurlCatalogFetcher, PricingCacheError,
    default_pricing_cache_dir, load_active_catalog, refresh_cached_catalog,
};
use crate::watcher::plan_watch_directories;

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupBy {
    #[default]
    Tool,
    Model,
    Subagent,
    Day,
}

impl FromStr for GroupBy {
    type Err = CliError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "tool" => Ok(Self::Tool),
            "model" => Ok(Self::Model),
            "subagent" => Ok(Self::Subagent),
            "day" => Ok(Self::Day),
            other => Err(CliError::Args(format!(
                "invalid --by value `{other}` (expected one of: tool, model, subagent, day)"
            ))),
        }
    }
}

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

struct LocalArgs {
    config_path: Option<PathBuf>,
    no_scan: bool,
    json: bool,
    group_by: GroupBy,
    since: Option<Timestamp>,
    until: Option<Timestamp>,
    month: Option<(i32, u32)>,
    tool: Option<Tool>,
    model: Option<String>,
    subagents: SubagentFilter,
}

#[derive(Serialize)]
struct BreakdownRow {
    key: String,
    tokens: TokenCounts,
    total_tokens: u64,
    event_count: u64,
    cost_nanodollars: u64,
    cost_usd: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    plan_price_nanodollars: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    roi_bps: Option<u64>,
}

#[derive(Serialize)]
struct LocalJsonReport {
    group_by: GroupBy,
    total_tokens: TokenCounts,
    total_token_count: u64,
    total_events: u64,
    total_cost_nanodollars: u64,
    total_cost_usd: String,
    plan_price_nanodollars: u64,
    plan_price_usd: String,
    roi_bps: Option<u64>,
    unpriced_models: Vec<String>,
    unpriced_events: u64,
    breakdowns: Vec<BreakdownRow>,
}

fn day_bound(date: Date, is_until: bool) -> Result<Timestamp, jiff::Error> {
    let time = if is_until { Time::MAX } else { Time::MIN };
    TimeZone::UTC.to_timestamp(date.to_datetime(time))
}

fn parse_utc_bound(raw: &str, is_until: bool) -> Result<Timestamp, CliError> {
    if let Ok(ts) = raw.parse::<Timestamp>() {
        return Ok(ts);
    }
    if let Ok(ts) = Date::strptime("%Y-%m-%d", raw).and_then(|date| day_bound(date, is_until)) {
        return Ok(ts);
    }
    Err(CliError::Args(format!(
        "invalid UTC timestamp or date `{raw}` (expected RFC3339 or YYYY-MM-DD)"
    )))
}

fn parse_month(raw: &str) -> Result<(i32, u32), CliError> {
    let mut parts = raw.split('-');
    let (Some(y_str), Some(m_str), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(CliError::Args(format!(
            "invalid --month value `{raw}` (expected YYYY-MM)"
        )));
    };
    let year: i32 = y_str
        .parse()
        .map_err(|_| CliError::Args(format!("invalid year in --month `{raw}`")))?;
    let month: u32 = m_str
        .parse()
        .map_err(|_| CliError::Args(format!("invalid month in --month `{raw}`")))?;
    if !(1..=12).contains(&month) {
        return Err(CliError::Args(format!(
            "month out of range in --month `{raw}`"
        )));
    }
    Ok((year, month))
}

fn month_bounds(year: i32, month: u32) -> Result<(Timestamp, Timestamp), CliError> {
    let invalid = || CliError::Args(format!("invalid month {year:04}-{month:02}"));
    let y = i16::try_from(year).map_err(|_| invalid())?;
    let m = i8::try_from(month).map_err(|_| invalid())?;
    let start_date = Date::new(y, m, 1).map_err(|_| invalid())?;
    let start = day_bound(start_date, false).map_err(|_| invalid())?;
    let end = day_bound(start_date.last_of_month(), true).map_err(|_| invalid())?;
    Ok((start, end))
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

fn parse_local_args(args: &[String]) -> Result<LocalArgs, CliError> {
    let mut parsed = LocalArgs {
        config_path: None,
        no_scan: false,
        json: false,
        group_by: GroupBy::Tool,
        since: None,
        until: None,
        month: None,
        tool: None,
        model: None,
        subagents: SubagentFilter::All,
    };

    let mut subagents_only = false;
    let mut exclude_subagents = false;
    let mut i = 0;

    while i < args.len() {
        let arg = &args[i];
        let (flag, inline_val) = match arg.split_once('=') {
            Some((f, v)) => (f, Some(v.to_owned())),
            None => (arg.as_str(), None),
        };

        match flag {
            "--config" => {
                let val = match inline_val {
                    Some(v) => v,
                    None => take_value(args, &mut i, "--config")?,
                };
                parsed.config_path = Some(PathBuf::from(val));
            }
            "--no-scan" => parsed.no_scan = true,
            "--json" => parsed.json = true,
            "--by" => {
                let val = match inline_val {
                    Some(v) => v,
                    None => take_value(args, &mut i, "--by")?,
                };
                parsed.group_by = GroupBy::from_str(&val)?;
            }
            "--since" => {
                let val = match inline_val {
                    Some(v) => v,
                    None => take_value(args, &mut i, "--since")?,
                };
                parsed.since = Some(parse_utc_bound(&val, false)?);
            }
            "--until" => {
                let val = match inline_val {
                    Some(v) => v,
                    None => take_value(args, &mut i, "--until")?,
                };
                parsed.until = Some(parse_utc_bound(&val, true)?);
            }
            "--month" => {
                let val = match inline_val {
                    Some(v) => v,
                    None => take_value(args, &mut i, "--month")?,
                };
                parsed.month = Some(parse_month(&val)?);
            }
            "--tool" => {
                let val = match inline_val {
                    Some(v) => v,
                    None => take_value(args, &mut i, "--tool")?,
                };
                parsed.tool =
                    Some(Tool::from_str(&val).map_err(|e| CliError::Args(e.to_string()))?);
            }
            "--model" => {
                let val = match inline_val {
                    Some(v) => v,
                    None => take_value(args, &mut i, "--model")?,
                };
                parsed.model = Some(val);
            }
            "--subagents-only" => subagents_only = true,
            "--exclude-subagents" => exclude_subagents = true,
            other => {
                return Err(CliError::Args(format!(
                    "unknown argument for `tokonomi local`: {other}"
                )));
            }
        }
        i += 1;
    }

    if subagents_only && exclude_subagents {
        return Err(CliError::Args(
            "--subagents-only and --exclude-subagents cannot be combined".to_owned(),
        ));
    }
    parsed.subagents = if subagents_only {
        SubagentFilter::OnlySubagents
    } else if exclude_subagents {
        SubagentFilter::ExcludeSubagents
    } else {
        SubagentFilter::All
    };

    Ok(parsed)
}

fn format_roi_bps(roi_bps: Option<u64>) -> String {
    match roi_bps {
        Some(bps) => {
            let whole = bps / 10_000;
            let hundredths = (bps % 10_000) / 100;
            format!("{whole}.{hundredths:02}x")
        }
        None => "n/a".to_owned(),
    }
}

fn build_breakdowns(
    events: &[UsageEvent],
    group_by: GroupBy,
    catalog: &PriceCatalog,
    pricing: &PricingConfig,
) -> Vec<BreakdownRow> {
    match group_by {
        GroupBy::Tool => {
            let mut by_tool: BTreeMap<Tool, (TokenCounts, Vec<UsageEvent>)> = BTreeMap::new();
            for ev in events {
                let entry = by_tool
                    .entry(ev.tool)
                    .or_insert_with(|| (TokenCounts::default(), Vec::new()));
                entry.0 = entry.0.saturating_add(&ev.tokens);
                entry.1.push(ev.clone());
            }

            let mut rows = Vec::new();
            for (tool, (tokens, group_events)) in by_tool {
                let rep = price_events(&group_events, catalog, pricing);
                let plan_price = pricing.plan_prices_nanodollars.get(&tool).copied();
                let roi_bps =
                    plan_price.and_then(|p| compute_roi_bps(rep.total_cost_nanodollars, p));
                rows.push(BreakdownRow {
                    key: tool.as_str().to_owned(),
                    total_tokens: tokens.total(),
                    tokens,
                    event_count: u64::try_from(group_events.len()).unwrap_or(u64::MAX),
                    cost_nanodollars: rep.total_cost_nanodollars,
                    cost_usd: format_usd_from_nanodollars(rep.total_cost_nanodollars),
                    plan_price_nanodollars: plan_price,
                    roi_bps,
                });
            }
            rows
        }
        GroupBy::Model => {
            let mut by_model: BTreeMap<String, (TokenCounts, Vec<UsageEvent>)> = BTreeMap::new();
            for ev in events {
                let entry = by_model
                    .entry(ev.model.clone())
                    .or_insert_with(|| (TokenCounts::default(), Vec::new()));
                entry.0 = entry.0.saturating_add(&ev.tokens);
                entry.1.push(ev.clone());
            }

            let mut rows = Vec::new();
            for (model, (tokens, group_events)) in by_model {
                let rep = price_events(&group_events, catalog, pricing);
                rows.push(BreakdownRow {
                    key: model,
                    total_tokens: tokens.total(),
                    tokens,
                    event_count: u64::try_from(group_events.len()).unwrap_or(u64::MAX),
                    cost_nanodollars: rep.total_cost_nanodollars,
                    cost_usd: format_usd_from_nanodollars(rep.total_cost_nanodollars),
                    plan_price_nanodollars: None,
                    roi_bps: None,
                });
            }
            rows
        }
        GroupBy::Subagent => {
            let mut by_sub: BTreeMap<&'static str, (TokenCounts, Vec<UsageEvent>)> =
                BTreeMap::new();
            for ev in events {
                let label = if ev.is_subagent { "subagent" } else { "main" };
                let entry = by_sub
                    .entry(label)
                    .or_insert_with(|| (TokenCounts::default(), Vec::new()));
                entry.0 = entry.0.saturating_add(&ev.tokens);
                entry.1.push(ev.clone());
            }

            let mut rows = Vec::new();
            for (label, (tokens, group_events)) in by_sub {
                let rep = price_events(&group_events, catalog, pricing);
                rows.push(BreakdownRow {
                    key: label.to_owned(),
                    total_tokens: tokens.total(),
                    tokens,
                    event_count: u64::try_from(group_events.len()).unwrap_or(u64::MAX),
                    cost_nanodollars: rep.total_cost_nanodollars,
                    cost_usd: format_usd_from_nanodollars(rep.total_cost_nanodollars),
                    plan_price_nanodollars: None,
                    roi_bps: None,
                });
            }
            rows
        }
        GroupBy::Day => {
            let mut by_day: BTreeMap<String, (TokenCounts, Vec<UsageEvent>)> = BTreeMap::new();
            for ev in events {
                let day = ev.timestamp.strftime("%Y-%m-%d").to_string();
                let entry = by_day
                    .entry(day)
                    .or_insert_with(|| (TokenCounts::default(), Vec::new()));
                entry.0 = entry.0.saturating_add(&ev.tokens);
                entry.1.push(ev.clone());
            }

            let mut rows = Vec::new();
            for (day, (tokens, group_events)) in by_day {
                let rep = price_events(&group_events, catalog, pricing);
                rows.push(BreakdownRow {
                    key: day,
                    total_tokens: tokens.total(),
                    tokens,
                    event_count: u64::try_from(group_events.len()).unwrap_or(u64::MAX),
                    cost_nanodollars: rep.total_cost_nanodollars,
                    cost_usd: format_usd_from_nanodollars(rep.total_cost_nanodollars),
                    plan_price_nanodollars: None,
                    roi_bps: None,
                });
            }
            rows
        }
    }
}

fn render_text_report(report: &LocalJsonReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "Tokonomi Local Summary");
    let _ = writeln!(
        out,
        "Total: {} tokens ({} events) | API Cost: {} | Plan: {} | ROI: {}",
        report.total_token_count,
        report.total_events,
        report.total_cost_usd,
        report.plan_price_usd,
        format_roi_bps(report.roi_bps)
    );
    let _ = writeln!(out);

    for row in &report.breakdowns {
        let plan_str = row
            .plan_price_nanodollars
            .map_or_else(|| "n/a".to_owned(), format_usd_from_nanodollars);
        let _ = writeln!(
            out,
            "{}: {} tokens (in={} out={} think={} cache_read={} cache_w5m={} cache_w1h={}) | API Cost: {} | Plan: {} | ROI: {}",
            row.key,
            row.total_tokens,
            row.tokens.input_tokens,
            row.tokens.output_tokens,
            row.tokens.thinking_tokens,
            row.tokens.cache_read_tokens,
            row.tokens.cache_write_5m_tokens,
            row.tokens.cache_write_1h_tokens,
            row.cost_usd,
            plan_str,
            format_roi_bps(row.roi_bps),
        );
    }

    if !report.unpriced_models.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "Warning: {} unpriced events for models: {}",
            report.unpriced_events,
            report.unpriced_models.join(", ")
        );
    }

    out
}

fn run_local(
    args: &[String],
    cache_dir: &Path,
    fetcher: &dyn CatalogFetcher,
    now: Timestamp,
) -> Result<String, CliError> {
    let parsed = parse_local_args(args)?;
    let default_cfg = default_config_path();
    let config = load_config(parsed.config_path.as_deref(), &default_cfg)?;

    let db_path = config.db_path.clone().unwrap_or_else(default_db_path);
    let mut store = TokonomiStore::open(&db_path)?;

    if !parsed.no_scan {
        let sources = crate::agent_cmd::agent_sources(&config);
        let _ = crate::agent_cmd::scan_into_store(&mut store, &sources)?;
    }

    let endpoints = CatalogEndpoints::default();
    let _ = refresh_cached_catalog(cache_dir, &endpoints, fetcher, now, false);
    let bundled = bundled_price_catalog();
    let catalog = load_active_catalog(cache_dir, &bundled);

    let (mut since, mut until) = match parsed.month {
        Some((y, m)) => {
            let (s, u) = month_bounds(y, m)?;
            (Some(s), Some(u))
        }
        None => (None, None),
    };
    if parsed.since.is_some() {
        since = parsed.since;
    }
    if parsed.until.is_some() {
        until = parsed.until;
    }

    let filter = QueryFilter {
        since,
        until,
        tool: parsed.tool,
        model: parsed.model,
        subagents: parsed.subagents,
    };

    let events = store.query_local_events(&filter)?;
    let plan_prices = resolve_plan_prices(&config.subscriptions);
    let pricing = PricingConfig {
        plan_prices_nanodollars: plan_prices.by_tool.clone(),
    };
    let breakdowns = build_breakdowns(&events, parsed.group_by, &catalog, &pricing);

    let mut total_tokens = TokenCounts::default();
    for ev in &events {
        total_tokens = total_tokens.saturating_add(&ev.tokens);
    }
    let total_events = u64::try_from(events.len()).unwrap_or(u64::MAX);

    let pricing_report = price_events(&events, &catalog, &pricing);
    let plan_price_nanodollars: u64 = match parsed.tool {
        Some(tool) => plan_prices.by_tool.get(&tool).copied().unwrap_or(0),
        None => plan_prices.overall_nanodollars,
    };
    let roi_bps = compute_roi_bps(
        pricing_report.total_cost_nanodollars,
        plan_price_nanodollars,
    );

    let report = LocalJsonReport {
        group_by: parsed.group_by,
        total_token_count: total_tokens.total(),
        total_tokens,
        total_events,
        total_cost_nanodollars: pricing_report.total_cost_nanodollars,
        total_cost_usd: format_usd_from_nanodollars(pricing_report.total_cost_nanodollars),
        plan_price_nanodollars,
        plan_price_usd: format_usd_from_nanodollars(plan_price_nanodollars),
        roi_bps,
        unpriced_models: pricing_report.unpriced_models.into_iter().collect(),
        unpriced_events: pricing_report.unpriced_events,
        breakdowns,
    };

    if parsed.json {
        serde_json::to_string_pretty(&report).map_err(|e| CliError::Store(StoreError::Json(e)))
    } else {
        Ok(render_text_report(&report))
    }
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

fn run_agent_enroll(
    args: &[String],
    transport: &dyn HubTransport,
    credentials_path: &Path,
    local_machine_id: Option<&str>,
) -> Result<String, CliError> {
    let mut positional = Vec::new();
    let mut allow_insecure_http = false;
    let mut force = false;
    let mut hostname = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--allow-insecure-http" => allow_insecure_http = true,
            "--force" => force = true,
            "--hostname" => hostname = Some(next_value(&mut it, "--hostname")?),
            other if other.starts_with("--") => {
                return Err(CliError::Args(format!(
                    "unknown argument for `tokonomi agent enroll`: {other}"
                )));
            }
            other => positional.push(other.to_owned()),
        }
    }
    let [hub_url, join_token] = positional.as_slice() else {
        return Err(CliError::Args(
            "usage: tokonomi agent enroll <hub_url> <join_token> [--allow-insecure-http] [--force] [--hostname <name>]"
                .to_owned(),
        ));
    };
    let hostname = hostname.unwrap_or_else(system_hostname);
    let credentials = enroll_with_local_machine_id(
        transport,
        &EnrollOptions {
            hub_url,
            join_token,
            hostname: &hostname,
            credentials_path,
            allow_insecure_http,
            force,
        },
        local_machine_id,
    )?;
    Ok(format!(
        "Enrolled as machine {}; credentials saved to {}\n",
        credentials.machine_id,
        credentials_path.display()
    ))
}

fn run_agent(args: &[String]) -> Result<String, CliError> {
    let home = crate::config::home_dir().unwrap_or_else(|| PathBuf::from("."));
    run_agent_with(
        args,
        &|| Box::new(CurlHubTransport),
        &tokonomi_agent::service::OsServiceInstaller::new(home),
    )
}

#[cfg(feature = "hub")]
pub fn run_hub_with(
    args: &[String],
    installer: &dyn tokonomi_agent::service::ServiceInstaller,
) -> Result<String, CliError> {
    crate::hub_cmd::run_hub_with(args, installer)
}

pub fn run_agent_with(
    args: &[String],
    transport: crate::agent_cmd::TransportFactory<'_>,
    installer: &dyn tokonomi_agent::service::ServiceInstaller,
) -> Result<String, CliError> {
    if let Some((first, rest)) = args.split_first() {
        if first == "enroll" {
            let local_machine_id = peek_local_machine_id(&default_db_path()).ok().flatten();
            return run_agent_enroll(
                rest,
                transport().as_ref(),
                &default_credentials_path(),
                local_machine_id.as_deref(),
            );
        }
        if let Some(result) =
            crate::agent_cmd::run_agent_subcommand(first, rest, transport, installer)
        {
            return result;
        }
    }
    let mut config_path: Option<PathBuf> = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--config" => config_path = Some(PathBuf::from(next_value(&mut it, "--config")?)),
            "--once" => {}
            other => {
                return Err(CliError::Args(format!(
                    "unknown argument for `tokonomi agent`: {other}"
                )));
            }
        }
    }

    let default_cfg = default_config_path();
    let config = load_config(config_path.as_deref(), &default_cfg)?;
    let db_path = config.db_path.clone().unwrap_or_else(default_db_path);
    let mut store = TokonomiStore::open(&db_path)?;
    let sources = crate::agent_cmd::agent_sources(&config);
    let plan = plan_watch_directories(&sources);
    let stats = crate::agent_cmd::scan_into_store(&mut store, &sources)?;
    Ok(format!(
        "Scanned {} files ({} events); watching {} directories ({} missing)\n",
        stats.files_scanned,
        stats.events_upserted,
        plan.watched.len(),
        plan.missing.len()
    ))
}

fn run_pricing(
    args: &[String],
    cache_dir: &Path,
    fetcher: &dyn CatalogFetcher,
    now: Timestamp,
) -> Result<String, CliError> {
    match args.first().map(String::as_str) {
        Some("update") => {
            if args.len() > 1 {
                return Err(CliError::Args(format!(
                    "unknown argument for `tokonomi pricing update`: {}",
                    args[1]
                )));
            }
            let endpoints = CatalogEndpoints::default();
            let summary = refresh_cached_catalog(cache_dir, &endpoints, fetcher, now, true)?;
            if !summary.any_succeeded {
                return Err(CliError::PricingCache(PricingCacheError::UpdateFailed(
                    "failed to refresh pricing catalogs; connect to the internet and re-run `tokonomi pricing update`"
                        .to_owned(),
                )));
            }
            let bundled = bundled_price_catalog();
            let active = load_active_catalog(cache_dir, &bundled);
            Ok(format!(
                "Pricing catalog up to date ({} models; litellm_updated={}, models_dev_updated={})\n",
                active.models.len(),
                summary.litellm_updated,
                summary.models_dev_updated
            ))
        }
        Some(other) => Err(CliError::Args(format!(
            "unknown subcommand for `tokonomi pricing`: {other} (expected `update`)"
        ))),
        None => Err(CliError::Args(
            "missing subcommand for `tokonomi pricing` (expected `update`)".to_owned(),
        )),
    }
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
            "missing subcommand (expected `local`, `agent`, `pricing`, or `hub`)".to_owned(),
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
        "local" => run_local(&strings[2..], cache_dir, fetcher, now),
        "agent" => run_agent(&strings[2..]),
        "pricing" => run_pricing(&strings[2..], cache_dir, fetcher, now),
        #[cfg(feature = "hub")]
        "hub" => crate::hub_cmd::run_hub(&strings[2..]),
        #[cfg(feature = "hub")]
        "dashboard" => crate::hub_cmd::run_dashboard(&strings[2..]),
        "-h" | "--help" | "help" => Ok(
            "Usage: tokonomi <local|agent|pricing|hub|dashboard> [OPTIONS]\n\nCommands:\n  local      Scan local tool logs and display usage & ROI summary\n  agent      Collect usage and sync it to a Hub (`agent enroll <hub_url> <join_token>`, `agent run`, `agent status`, `agent resync`, `agent install-service`)\n  pricing    Manage pricing catalogs (`tokonomi pricing update`)\n  hub        Manage the Hub (`hub serve`, `hub token create`, `hub machine list`, `hub machine revoke <id>`, `hub traces reindex`, `hub traces delete`, `hub install-service`)\n  dashboard  Serve the Hub dashboard over the local Tokonomi Store (`dashboard [--db <path>] [--config <path>]`)\n"
                .to_owned(),
        ),
        other => Err(CliError::Args(format!(
            "unknown subcommand `{other}` (expected `local`, `agent`, `pricing`, or `hub`)"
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
    use std::sync::Mutex;

    use crate::agent_auth::HubResponse;

    #[derive(Default)]
    struct RecordingTransport(Mutex<Vec<String>>);

    impl HubTransport for RecordingTransport {
        fn post(
            &self,
            _url: &str,
            _bearer: Option<&str>,
            body: &str,
        ) -> Result<HubResponse, String> {
            self.0.lock().unwrap().push(body.to_owned());
            Ok(HubResponse {
                status: 201,
                body: r#"{"machine_id":"m_test","machine_secret":"tks_abc"}"#.to_owned(),
            })
        }
    }

    fn run_agent_enroll(
        args: &[String],
        transport: &dyn HubTransport,
        credentials_path: &Path,
    ) -> Result<String, CliError> {
        super::run_agent_enroll(args, transport, credentials_path, None)
    }

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| (*w).to_owned()).collect()
    }

    fn sent_hostname(transport: &RecordingTransport) -> String {
        let bodies = transport.0.lock().unwrap();
        let body: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
        body["hostname"].as_str().unwrap().to_owned()
    }

    #[test]
    fn agent_enroll_parses_flags_and_writes_credentials() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("credentials.json");
        let transport = RecordingTransport::default();
        let out = run_agent_enroll(
            &args(&[
                "http://hub.example.com",
                "tkj_x",
                "--hostname",
                "box",
                "--allow-insecure-http",
            ]),
            &transport,
            &path,
        )
        .unwrap();
        assert!(
            out.contains("m_test") && out.contains(&path.display().to_string()),
            "{out}"
        );
        assert_eq!(sent_hostname(&transport), "box");
        assert!(path.exists());

        let again = run_agent_enroll(
            &args(&["https://hub.example.com", "tkj_x"]),
            &transport,
            &path,
        );
        assert!(again.is_err());
        let forced = run_agent_enroll(
            &args(&["https://hub.example.com", "tkj_x", "--force"]),
            &transport,
            &path,
        );
        assert!(forced.is_ok());
    }

    #[test]
    fn agent_enroll_defaults_hostname_to_system_hostname() {
        let dir = tempfile::TempDir::new().unwrap();
        let transport = RecordingTransport::default();
        run_agent_enroll(
            &args(&["https://hub.example.com", "tkj_x"]),
            &transport,
            &dir.path().join("credentials.json"),
        )
        .unwrap();
        let expected = std::process::Command::new("hostname")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "unknown".to_owned());
        assert_eq!(sent_hostname(&transport), expected);
        assert_ne!(expected, "");
    }

    #[test]
    fn agent_enroll_rejects_unknown_flags_and_wrong_arity() {
        let transport = RecordingTransport::default();
        let path = Path::new("/nonexistent/credentials.json");
        let err = run_agent_enroll(&args(&["https://h", "tkj_x", "--bogus"]), &transport, path)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("unknown argument") && err.contains("--bogus"),
            "{err}"
        );
        let err = run_agent_enroll(&args(&["https://h"]), &transport, path)
            .unwrap_err()
            .to_string();
        assert!(err.starts_with("usage"), "{err}");
        assert!(
            run_agent_enroll(
                &args(&["https://h", "tkj_x", "--hostname"]),
                &transport,
                path
            )
            .is_err()
        );
        assert!(transport.0.lock().unwrap().is_empty());
    }

    #[test]
    fn agent_scans_configured_sources_and_rejects_unknown_flags() {
        let dir = tempfile::TempDir::new().unwrap();
        let cfg = dir.path().join("config.json");
        std::fs::write(
            &cfg,
            serde_json::json!({
                "db_path": dir.path().join("t.sqlite"),
                "sources": { "claude_code": { "projects_dirs": [dir.path().join("missing")] },
                    "codex": { "sessions_dirs": [dir.path().join("missing")] }, "antigravity": { "conversations_dirs": [] } }
            })
            .to_string(),
        )
        .unwrap();
        let out = run_agent(&args(&["--config", &cfg.display().to_string(), "--once"])).unwrap();
        assert!(out.starts_with("Scanned 0 files"), "{out}");
        let err = run_agent(&args(&["--bogus"])).unwrap_err().to_string();
        assert!(
            err.contains("unknown argument for `tokonomi agent`"),
            "{err}"
        );
    }
}
