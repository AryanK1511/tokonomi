use std::collections::BTreeMap;
use std::str::FromStr;

use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use tokonomi_core::model::{TokenCounts, UsageEvent};
use tokonomi_core::pricing::{
    ConfiguredPrices, PricingReport, format_usd_from_nanodollars, price_events_by,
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
    pub(crate) pricing_status: String,
    pub(crate) key: String,
    pub(crate) tokens: TokenCounts,
    pub(crate) total_tokens: u64,
    pub(crate) event_count: u64,
    pub(crate) cost_nanodollars: u64,
    pub(crate) cost_usd: String,
    #[serde(rename = "isFallback")]
    pub(crate) is_fallback: bool,
}

#[derive(Serialize)]
pub(crate) struct LocalJsonReport {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) missing_tokens: BTreeMap<String, u64>,
    pub(crate) pricing_status: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) unresolved_repairs: Vec<tokonomi_core::model::Tool>,
    pub(crate) group_by: GroupBy,
    pub(crate) total_tokens: TokenCounts,
    pub(crate) total_token_count: u64,
    pub(crate) total_events: u64,
    pub(crate) cost_nanodollars: u64,
    pub(crate) total_cost_usd: String,
    pub(crate) actual_spend_usd: Option<String>,
    pub(crate) actual_spend_nanodollars: Option<u128>,
    pub(crate) time_zone: String,
    pub(crate) auto_review_estimates: BTreeMap<String, u64>,
    pub(crate) unpriced_models: Vec<String>,
    pub(crate) unpriced_events: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) omitted_groups: Option<usize>,
    pub(crate) breakdowns: Vec<BreakdownRow>,
}

pub(crate) fn build_breakdowns(
    events: &[UsageEvent],
    group_by: GroupBy,
    catalog: &ConfiguredPrices,
    zone: &TimeZone,
) -> (PricingReport, Vec<BreakdownRow>) {
    let (report, groups) = price_events_by(events, catalog, |event| match group_by {
        GroupBy::Tool => event.tool.as_str().to_owned(),
        GroupBy::Model => event.model.clone(),
        GroupBy::Subagent => if event.is_subagent {
            "subagent"
        } else {
            "main"
        }
        .to_owned(),
        GroupBy::Day => zone.to_datetime(event.timestamp).date().to_string(),
    });
    let rows = groups
        .into_iter()
        .map(|(key, group)| {
            let cost_nanodollars = group.nanodollars();
            BreakdownRow {
                pricing_status: group.status().into(),
                key,
                total_tokens: group.tokens.total(),
                tokens: group.tokens,
                event_count: group.event_count,
                cost_nanodollars,
                is_fallback: group.is_fallback,
                cost_usd: format_usd_from_nanodollars(cost_nanodollars.into()),
            }
        })
        .collect();
    (report, rows)
}
