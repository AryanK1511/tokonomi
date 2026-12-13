use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::value::RawValue;

use crate::model::Tool;

use super::catalog::catalog_price;
use super::error::ConfigError;
use super::policy::ALL_TOOLS;

const NANOS_PER_USD: u64 = 1_000_000_000;

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(try_from = "RawSubscription")]
pub struct Subscription {
    pub provider: String,
    pub plan: String,
    pub custom_monthly_nanodollars: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSubscription {
    provider: String,
    plan: String,
    #[serde(default)]
    custom_monthly_usd: Option<Box<RawValue>>,
}

impl TryFrom<RawSubscription> for Subscription {
    type Error = String;

    fn try_from(raw: RawSubscription) -> Result<Self, String> {
        let custom_monthly_nanodollars = raw
            .custom_monthly_usd
            .map(|v| parse_usd_nanodollars(v.get()).map_err(|e| e.message))
            .transpose()?;
        if custom_monthly_nanodollars.is_none() && catalog_price(&raw.provider, &raw.plan).is_none()
        {
            return Err(format!(
                "unknown plan `{}/{}`; set custom_monthly_usd for plans outside the Plan Catalog",
                raw.provider, raw.plan
            ));
        }
        Ok(Self {
            provider: raw.provider,
            plan: raw.plan,
            custom_monthly_nanodollars,
        })
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PlanPrices {
    pub by_tool: BTreeMap<Tool, u64>,
    pub overall_nanodollars: u64,
}

pub fn provider_for_tool(tool: Tool) -> &'static str {
    match tool {
        Tool::ClaudeCode => "anthropic",
        Tool::Codex => "openai",
        Tool::Antigravity => "google",
    }
}

pub fn parse_usd_nanodollars(json_literal: &str) -> Result<u64, ConfigError> {
    let invalid = || {
        ConfigError::invalid(format!(
            "invalid custom_monthly_usd `{json_literal}`: expected a non-negative number with at most 9 decimal places and no exponent"
        ))
    };
    let (whole, frac) = json_literal.split_once('.').unwrap_or((json_literal, ""));
    if frac.len() > 9 {
        return Err(invalid());
    }
    let whole: u64 = whole.parse().map_err(|_| invalid())?;
    let frac: u64 = format!("{frac:0<9}").parse().map_err(|_| invalid())?;
    whole
        .checked_mul(NANOS_PER_USD)
        .and_then(|n| n.checked_add(frac))
        .ok_or_else(invalid)
}

pub fn resolve_plan_prices(subscriptions: &[Subscription]) -> PlanPrices {
    let mut prices = PlanPrices::default();
    for sub in subscriptions {
        let price = sub
            .custom_monthly_nanodollars
            .or_else(|| catalog_price(&sub.provider, &sub.plan))
            .unwrap_or(0);
        prices.overall_nanodollars = prices.overall_nanodollars.saturating_add(price);
        if let Some(tool) = ALL_TOOLS
            .into_iter()
            .find(|t| provider_for_tool(*t) == sub.provider)
        {
            let slot = prices.by_tool.entry(tool).or_insert(0);
            *slot = slot.saturating_add(price);
        }
    }
    prices
}
