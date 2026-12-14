use std::path::{Path, PathBuf};
use std::str::FromStr;
use tokonomi_integrations::registry::tool_filter;

use jiff::Timestamp;
use jiff::civil::{Date, Time};
use jiff::tz::TimeZone;
use tokonomi_core::model::{TokenCounts, Tool};
use tokonomi_core::pricing::{
    PricingConfig, compute_roi_bps, format_usd_from_nanodollars, price_events,
};
use tokonomi_integrations::config::resolve_plan_prices;
use tokonomi_store::StoreError;
use tokonomi_store::TokonomiStore;
use tokonomi_store::{QueryFilter, SubagentFilter};

use crate::cli::{CliError, take_value};
use crate::config::{default_config_path, default_db_path, load_config};
use crate::pricing_cache::CatalogFetcher;
use crate::report::breakdown::{GroupBy, LocalJsonReport, build_breakdowns};
use crate::report::text::render_text_report;
use crate::scanner::{agent_sources, scan_into_store};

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
                parsed.tool = Some(
                    tool_filter(&val)
                        .ok_or_else(|| CliError::Args(format!("unknown tool: {val}")))?,
                );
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
        SubagentFilter::Only
    } else if exclude_subagents {
        SubagentFilter::Exclude
    } else {
        SubagentFilter::All
    };

    Ok(parsed)
}

pub(crate) fn run_local(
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

    let sources = agent_sources(&config);
    if let Some(id) = parsed.tool
        && !sources.registry.contains(id)
        && !store.historical_tools()?.contains(&id)
    {
        return Err(CliError::Args(format!("unknown tool: {}", id.as_str())));
    }
    if !parsed.no_scan {
        let _ = scan_into_store(&mut store, &sources)?;
    }

    let mut sources = crate::pricing_cache::PricingRefresh::load(cache_dir);
    sources.refresh_due(now, fetcher);
    let catalog = config.configured_prices(sources.catalog());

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
        auto_review_estimates: pricing_report.auto_review_estimates,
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
