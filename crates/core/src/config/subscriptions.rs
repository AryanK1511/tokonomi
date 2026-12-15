use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::value::RawValue;

use crate::model::{Tool, valid_integration_id};

use super::catalog::catalog_price;
use super::error::ConfigError;

const NANOS_PER_USD: u64 = 1_000_000_000;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SubscriptionPeriod {
    #[default]
    Monthly,
    Annual,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Subscription {
    pub id: String,
    pub provider: String,
    pub plan: String,
    #[serde(default)]
    pub period: SubscriptionPeriod,
    #[serde(default, rename = "price_usd", deserialize_with = "parse_price")]
    pub price_nanodollars: Option<u64>,
    #[serde(default = "included_by_default")]
    pub include_in_roi: bool,
}

fn included_by_default() -> bool {
    true
}

fn parse_price<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<u64>, D::Error> {
    let raw = Box::<RawValue>::deserialize(de)?;
    parse_usd_nanodollars(raw.get())
        .map(Some)
        .map_err(serde::de::Error::custom)
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageMapping {
    pub tool: Option<Tool>,
    pub provider: Option<String>,
    pub machine_id: Option<String>,
    pub subscription_id: Option<String>,
    pub api: Option<bool>,
}

pub(super) fn validate_subscriptions(
    plans: &[Subscription],
    mappings: &[UsageMapping],
) -> Result<(), ConfigError> {
    let mut ids = BTreeSet::new();
    for plan in plans {
        if !valid_integration_id(&plan.id) || !ids.insert(plan.id.as_str()) {
            return Err(ConfigError::invalid(format!(
                "invalid or duplicate subscriptions id: {}",
                plan.id
            )));
        }
        if plan.provider.trim().is_empty() || plan.plan.trim().is_empty() {
            return Err(ConfigError::invalid(format!(
                "subscription {} requires a provider and plan",
                plan.id
            )));
        }
        if plan.price_nanodollars.is_none()
            && (plan.period == SubscriptionPeriod::Annual
                || catalog_price(&plan.provider, &plan.plan).is_none())
        {
            return Err(ConfigError::invalid(format!(
                "subscription {} ({}/{}) requires price_usd",
                plan.id, plan.provider, plan.plan
            )));
        }
    }
    for (i, rule) in mappings.iter().enumerate() {
        let empty = |s: &String| s.trim().is_empty();
        if (rule.tool.is_none() && rule.machine_id.is_none() && rule.provider.is_none())
            || rule.machine_id.as_ref().is_some_and(empty)
            || rule.provider.as_ref().is_some_and(empty)
        {
            return Err(ConfigError::invalid(format!(
                "usage_mappings[{i}] requires nonblank selectors"
            )));
        }
        match (rule.api, rule.subscription_id.as_deref()) {
            (Some(true), None) => {}
            (None, Some(id)) if ids.contains(id) => {}
            _ => {
                return Err(ConfigError::invalid(format!(
                    "usage_mappings[{i}] requires either api: true or an existing subscription_id"
                )));
            }
        }
    }
    Ok(())
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PlanPrices {
    pub by_tool: BTreeMap<Tool, u64>,
    pub overall_nanodollars: u64,
}

pub fn parse_usd_nanodollars(json_literal: &str) -> Result<u64, ConfigError> {
    let invalid = || {
        ConfigError::invalid(format!(
            "invalid price_usd `{json_literal}`: expected a non-negative number with at most 9 decimal places and no exponent"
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

impl Subscription {
    pub fn price(&self) -> u64 {
        self.price_nanodollars
            .or_else(|| catalog_price(&self.provider, &self.plan))
            .unwrap_or_default()
    }
}
