use std::collections::BTreeMap;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent};
use tokonomi_core::pricing::{
    ConfiguredPrices, PricingConfig, compute_roi_bps, format_usd_from_nanodollars, price_events,
};

use crate::cli::CliError;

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

#[derive(Serialize)]
pub(crate) struct BreakdownRow {
    pub(crate) key: String,
    pub(crate) tokens: TokenCounts,
    pub(crate) total_tokens: u64,
    pub(crate) event_count: u64,
    pub(crate) cost_nanodollars: u64,
    pub(crate) cost_usd: String,
    #[serde(rename = "isFallback")]
    pub(crate) is_fallback: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) plan_price_nanodollars: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) roi_bps: Option<u64>,
}

#[derive(Serialize)]
pub(crate) struct LocalJsonReport {
    pub(crate) group_by: GroupBy,
    pub(crate) total_tokens: TokenCounts,
    pub(crate) total_token_count: u64,
    pub(crate) total_events: u64,
    pub(crate) total_cost_nanodollars: u64,
    pub(crate) total_cost_usd: String,
    pub(crate) plan_price_nanodollars: u64,
    pub(crate) plan_price_usd: String,
    pub(crate) roi_bps: Option<u64>,
    pub(crate) auto_review_estimates: BTreeMap<String, u64>,
    pub(crate) unpriced_models: Vec<String>,
    pub(crate) unpriced_events: u64,
    pub(crate) breakdowns: Vec<BreakdownRow>,
}

pub(crate) fn build_breakdowns(
    events: &[UsageEvent],
    group_by: GroupBy,
    catalog: &ConfiguredPrices,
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
                    is_fallback: !rep.auto_review_estimates.is_empty(),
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
                    is_fallback: !rep.auto_review_estimates.is_empty(),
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
                    is_fallback: !rep.auto_review_estimates.is_empty(),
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
                    is_fallback: !rep.auto_review_estimates.is_empty(),
                    cost_usd: format_usd_from_nanodollars(rep.total_cost_nanodollars),
                    plan_price_nanodollars: None,
                    roi_bps: None,
                });
            }
            rows
        }
    }
}
