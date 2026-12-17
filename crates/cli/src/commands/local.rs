use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use jiff::Timestamp;
use jiff::civil::{Date, Time};
use jiff::tz::TimeZone;
use tokonomi_core::billing::{ReportingMonth, reported_charges, reporting_time_zone};
use tokonomi_core::model::{TokenCounts, Tool};
use tokonomi_core::pricing::format_usd_from_nanodollars;
use tokonomi_integrations::registry::tool_filter;
use tokonomi_store::StoreError;
use tokonomi_store::TokonomiStore;
use tokonomi_store::{QueryFilter, SubagentFilter};

use crate::cli::{CliError, take_value};
use crate::config::{default_config_path, default_db_path, load_config};
use crate::pricing_cache::CatalogFetcher;
use crate::report::breakdown::{GroupBy, LocalJsonReport, build_breakdowns};
use crate::report::text::render_text_report;
use crate::scanner::{agent_sources, scan_into_store};

pub(crate) const HELP: &str =
    "Usage: tokonomi local [--config <path>] [--no-scan] [--json [--top <N>]] [--by <tool|model|subagent|day>]
  [--since <date>] [--until <date>] [--month <YYYY-MM>] [--tool <id>] [--model <name>]
  [--subagents-only | --exclude-subagents]
  --top N  Return compact JSON with the N largest groups by tokens and full totals.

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
actual_spend_usd contains separate tool-reported charges (null if unavailable).
";

struct LocalArgs {
    config_path: Option<PathBuf>,
    no_scan: bool,
    json: bool,
    top: Option<NonZeroUsize>,
    group_by: GroupBy,
    since: Option<Timestamp>,
    until: Option<Timestamp>,
    month: Option<String>,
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

fn parse_local_args(args: &[String]) -> Result<LocalArgs, CliError> {
    let mut parsed = LocalArgs {
        config_path: None,
        no_scan: false,
        json: false,
        top: None,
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
            "--top" => {
                let val = match inline_val {
                    Some(v) => v,
                    None => take_value(args, &mut i, "--top")?,
                };
                parsed.top =
                    Some(val.parse().map_err(|_| {
                        CliError::Args("--top requires a positive integer".to_owned())
                    })?);
            }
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
                parsed.month = Some(val);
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

    if parsed.top.is_some() && !parsed.json {
        return Err(CliError::Args("--top requires --json".to_owned()));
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

    let zone = reporting_time_zone(config.reporting_time_zone.as_deref(), None)
        .map_err(|e| CliError::Args(e.message))?;
    let month = parsed
        .month
        .as_deref()
        .map(|month| ReportingMonth::new(month, &zone))
        .transpose()
        .map_err(|e| CliError::Args(e.message))?;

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
    let current = sources.catalog();
    let history = store.observe_catalog(&current)?;
    let catalog = config
        .configured_prices(current)
        .with_history(history.into());

    let (since, until) = if let Some(month) = month {
        let last = month
            .end
            .checked_sub(std::time::Duration::from_micros(1))
            .map_err(|e| CliError::Args(e.to_string()))?;
        (
            Some(parsed.since.unwrap_or(month.start).max(month.start)),
            Some(parsed.until.unwrap_or(last).min(last)),
        )
    } else {
        (parsed.since, parsed.until)
    };

    let filter = QueryFilter {
        since,
        until,
        tool: parsed.tool,
        model: parsed.model,
        subagents: parsed.subagents,
    };

    let events = store.query_local_events(&filter)?;
    let actual_spend_nanodollars = reported_charges(&events);

    let mut total_tokens = TokenCounts::default();
    for ev in &events {
        total_tokens = total_tokens.saturating_add(&ev.tokens);
    }
    let total_events = u64::try_from(events.len()).unwrap_or(u64::MAX);

    let (pricing_report, mut breakdowns) =
        build_breakdowns(&events, parsed.group_by, &catalog, &zone);
    let omitted_groups = parsed.top.map(|limit| {
        breakdowns
            .sort_unstable_by(|a, b| b.total_tokens.cmp(&a.total_tokens).then(a.key.cmp(&b.key)));
        let omitted = breakdowns.len().saturating_sub(limit.get());
        breakdowns.truncate(limit.get());
        omitted
    });

    let report = LocalJsonReport {
        unresolved_repairs: store
            .local_inventory()?
            .into_iter()
            .filter(|item| {
                item.error == Some(tokonomi_core::inventory::IntegrationError::UnresolvedRepair)
            })
            .map(|item| item.id)
            .collect(),
        missing_tokens: pricing_report.pricing.missing_tokens,
        pricing_status: pricing_report.pricing.status,
        group_by: parsed.group_by,
        total_token_count: total_tokens.total(),
        total_tokens,
        total_events,
        cost_nanodollars: pricing_report.total_cost_nanodollars,
        total_cost_usd: format_usd_from_nanodollars(pricing_report.total_cost_nanodollars.into()),
        actual_spend_usd: actual_spend_nanodollars.map(format_usd_from_nanodollars),
        actual_spend_nanodollars,
        time_zone: zone.iana_name().unwrap_or("UTC").to_owned(),
        auto_review_estimates: pricing_report.auto_review_estimates,
        unpriced_models: pricing_report.unpriced_models.into_iter().collect(),
        unpriced_events: pricing_report.unpriced_events,
        omitted_groups,
        breakdowns,
    };

    if parsed.top.is_some() {
        serde_json::to_string(&report).map_err(|e| CliError::Store(StoreError::Json(e)))
    } else if parsed.json {
        serde_json::to_string_pretty(&report).map_err(|e| CliError::Store(StoreError::Json(e)))
    } else {
        Ok(render_text_report(&report))
    }
}
