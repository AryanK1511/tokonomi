use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent};
use tokonomi_core::pricing::{
    PriceCatalog, PricingConfig, bundled_price_catalog, compute_roi_bps,
    format_usd_from_nanodollars, price_events,
};
use tokonomi_store::error::StoreError;
use tokonomi_store::store::{LocalStore, QueryFilter, SubagentFilter};

use crate::config::{
    ConfigError, SourcesConfig, default_config_path, default_db_path, load_config,
    resolve_effective_sources,
};
use crate::pricing_cache::{
    CatalogEndpoints, CatalogFetcher, CurlCatalogFetcher, PricingCacheError,
    default_pricing_cache_dir, load_active_catalog, refresh_cached_catalog,
};
use crate::scanner::scan_sources;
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
    #[error("{0}")]
    Args(String),
}

struct LocalArgs {
    config_path: Option<PathBuf>,
    no_scan: bool,
    json: bool,
    group_by: GroupBy,
    since: Option<DateTime<Utc>>,
    until: Option<DateTime<Utc>>,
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

fn parse_utc_bound(raw: &str, is_until: bool) -> Result<DateTime<Utc>, CliError> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return Ok(dt.with_timezone(&Utc));
    }
    if let Ok(date) = NaiveDate::parse_from_str(raw, "%Y-%m-%d") {
        let dt = if is_until {
            date.and_hms_nano_opt(23, 59, 59, 999_999_999)
        } else {
            date.and_hms_opt(0, 0, 0)
        };
        if let Some(naive) = dt {
            return Ok(Utc.from_utc_datetime(&naive));
        }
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

fn month_bounds(year: i32, month: u32) -> Result<(DateTime<Utc>, DateTime<Utc>), CliError> {
    let start_date = NaiveDate::from_ymd_opt(year, month, 1)
        .ok_or_else(|| CliError::Args(format!("invalid month {year:04}-{month:02}")))?;
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let next_start = NaiveDate::from_ymd_opt(next_year, next_month, 1)
        .ok_or_else(|| CliError::Args(format!("invalid next month for {year:04}-{month:02}")))?;
    let end_date = next_start
        .pred_opt()
        .ok_or_else(|| CliError::Args(format!("invalid end date for {year:04}-{month:02}")))?;

    let start = start_date
        .and_hms_opt(0, 0, 0)
        .map(|n| Utc.from_utc_datetime(&n))
        .ok_or_else(|| CliError::Args("failed to construct month start".to_owned()))?;
    let end = end_date
        .and_hms_nano_opt(23, 59, 59, 999_999_999)
        .map(|n| Utc.from_utc_datetime(&n))
        .ok_or_else(|| CliError::Args("failed to construct month end".to_owned()))?;
    Ok((start, end))
}

fn take_value(args: &[String], idx: &mut usize, flag: &str) -> Result<String, CliError> {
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
                let day = ev.timestamp.format("%Y-%m-%d").to_string();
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
    now: DateTime<Utc>,
) -> Result<String, CliError> {
    let parsed = parse_local_args(args)?;
    let default_cfg = default_config_path();
    let config = load_config(parsed.config_path.as_deref(), &default_cfg)?;

    let db_path = config.db_path.clone().unwrap_or_else(default_db_path);
    let mut store = LocalStore::open(&db_path)?;

    if !parsed.no_scan {
        let use_default_ag =
            parsed.config_path.is_none() && config.sources == SourcesConfig::default();
        let sources = resolve_effective_sources(&config.sources, use_default_ag);
        let _ = scan_sources(&mut store, &sources)?;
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

    let events = store.query_events(&filter)?;
    let breakdowns = build_breakdowns(&events, parsed.group_by, &catalog, &config.pricing);

    let mut total_tokens = TokenCounts::default();
    for ev in &events {
        total_tokens = total_tokens.saturating_add(&ev.tokens);
    }
    let total_events = u64::try_from(events.len()).unwrap_or(u64::MAX);

    let pricing_report = price_events(&events, &catalog, &config.pricing);
    let plan_price_nanodollars: u64 = match parsed.tool {
        Some(tool) => config
            .pricing
            .plan_prices_nanodollars
            .get(&tool)
            .copied()
            .unwrap_or(0),
        None => config
            .pricing
            .plan_prices_nanodollars
            .values()
            .copied()
            .fold(0u64, u64::saturating_add),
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

fn run_agent(args: &[String]) -> Result<String, CliError> {
    let mut config_path: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--config" => {
                let val = take_value(args, &mut i, "--config")?;
                config_path = Some(PathBuf::from(val));
            }
            "--once" => {}
            other => {
                return Err(CliError::Args(format!(
                    "unknown argument for `tokonomi agent`: {other}"
                )));
            }
        }
        i += 1;
    }

    let default_cfg = default_config_path();
    let config = load_config(config_path.as_deref(), &default_cfg)?;
    let db_path = config.db_path.clone().unwrap_or_else(default_db_path);
    let mut store = LocalStore::open(&db_path)?;
    let use_default_ag = config_path.is_none() && config.sources == SourcesConfig::default();
    let sources = resolve_effective_sources(&config.sources, use_default_ag);
    let plan = plan_watch_directories(&sources);
    let stats = scan_sources(&mut store, &sources)?;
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
    now: DateTime<Utc>,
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
    now: DateTime<Utc>,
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
            "missing subcommand (expected `local`, `agent`, or `pricing`)".to_owned(),
        ));
    };

    match subcommand {
        "local" => run_local(&strings[2..], cache_dir, fetcher, now),
        "agent" => run_agent(&strings[2..]),
        "pricing" => run_pricing(&strings[2..], cache_dir, fetcher, now),
        "-h" | "--help" | "help" => Ok(
            "Usage: tokonomi <local|agent|pricing> [OPTIONS]\n\nCommands:\n  local    Scan local tool logs and display usage & ROI summary\n  agent    Run local collector scan\n  pricing  Manage pricing catalogs (`tokonomi pricing update`)\n"
                .to_owned(),
        ),
        other => Err(CliError::Args(format!(
            "unknown subcommand `{other}` (expected `local`, `agent`, or `pricing`)"
        ))),
    }
}

pub fn run_cli<I, T>(args: I) -> Result<String, CliError>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let cache_dir = default_pricing_cache_dir();
    let fetcher = CurlCatalogFetcher;
    run_cli_with_fetcher(args, &cache_dir, &fetcher, Utc::now())
}
