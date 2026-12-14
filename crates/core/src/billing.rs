//! Account assignments and historical prices. Behavior in spec/config.md and spec/collection.md.

use crate::config::ConfigError;
use crate::model::{Tool, UsageEvent};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use ts_rs::TS;

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, TS)]
#[serde(default, deny_unknown_fields)]
#[ts(export)]
pub struct Billing {
    pub accounts: Vec<BillingAccount>,
    pub assignments: Vec<Assignment>,
    pub reports: Vec<UsageReport>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Payer {
    Personal,
    Employer,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum BillingKind {
    Subscription,
    Metered,
    Prepaid,
    Free,
    SelfHosted,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct BillingAccount {
    pub id: String,
    pub name: String,
    pub payer: Payer,
    pub kind: BillingKind,
    pub provider: Option<String>,
    pub scope_id: Option<String>,
    #[serde(default)]
    pub prices: Vec<PeriodPrice>,
    #[serde(default)]
    pub charges: Vec<Charge>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct PeriodPrice {
    pub month: String,
    pub months: u32,
    #[serde(with = "amount")]
    #[ts(type = "string")]
    pub nanodollars: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ChargeKind {
    Payment,
    TopUp,
    Consumption,
    Metered,
    Overage,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct Charge {
    pub id: String,
    pub month: String,
    pub kind: ChargeKind,
    #[serde(with = "amount")]
    #[ts(type = "string")]
    pub nanodollars: u64,
}

mod amount {
    use serde::Deserialize;
    pub(super) fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
        let raw = String::deserialize(d)?;
        if !raw.bytes().all(|b| b.is_ascii_digit()) {
            return Err(serde::de::Error::custom(
                "nanodollars must be unsigned decimal digits",
            ));
        }
        raw.parse().map_err(serde::de::Error::custom)
    }
    pub(super) fn serialize<S: serde::Serializer>(value: &u64, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(value)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct Assignment {
    pub account: String,
    pub machine_id: Option<String>,
    pub tool: Option<Tool>,
    pub session_id: Option<String>,
    pub provider: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TokenDefinition {
    Disjoint,
    Other,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct UsageReport {
    pub account: String,
    pub provider: String,
    pub month: String,
    #[ts(type = "number | bigint")]
    pub tokens: u64,
    pub definition: TokenDefinition,
    pub response_hash: Option<String>,
}

pub fn month_index(month: &str) -> Option<u32> {
    let (year, m) = month.split_once('-')?;
    if year.len() != 4 || m.len() != 2 || !year.bytes().chain(m.bytes()).all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let m = m.parse::<u32>().ok()?;
    if !(1..=12).contains(&m) {
        return None;
    }
    Some(year.parse::<u32>().ok()? * 12 + m - 1)
}

pub fn monthly_share(amount: u64, months: u32, index: u32) -> Option<u64> {
    if index >= months {
        return None;
    }
    let count = u64::from(months);
    Some(amount / count + u64::from(u64::from(index) < amount % count))
}

fn invalid_name(value: &str) -> bool {
    value.trim().is_empty() || value.contains(char::is_control)
}

pub fn valid_response_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

impl Billing {
    pub fn validate(&self) -> Result<(), ConfigError> {
        let mut ids = BTreeSet::new();
        for a in &self.accounts {
            if a.id.parse::<Tool>().is_err()
                || !ids.insert(&a.id)
                || invalid_name(&a.name)
                || a.provider.as_deref().is_some_and(invalid_name)
                || a.scope_id.as_deref().is_some_and(invalid_name)
            {
                return Err(ConfigError::invalid(format!(
                    "invalid or duplicate billing account {}",
                    a.id
                )));
            }
            let mut charges = BTreeSet::new();
            for c in &a.charges {
                if c.id.parse::<Tool>().is_err()
                    || !charges.insert(&c.id)
                    || month_index(&c.month).is_none()
                {
                    return Err(ConfigError::invalid(format!(
                        "invalid or duplicate charge in account {}",
                        a.id
                    )));
                }
            }
            let mut months = BTreeSet::new();
            for price in &a.prices {
                if !(1..=120).contains(&price.months)
                    || month_index(&price.month).is_none()
                    || !months.insert(&price.month)
                {
                    return Err(ConfigError::invalid(format!(
                        "invalid or duplicate price period in account {}",
                        a.id
                    )));
                }
            }
        }
        for rule in &self.assignments {
            if !ids.contains(&rule.account)
                || rule.specificity() == 0
                || [&rule.machine_id, &rule.session_id, &rule.provider]
                    .into_iter()
                    .flatten()
                    .any(|s| invalid_name(s))
            {
                return Err(ConfigError::invalid(format!(
                    "invalid assignment for account {}",
                    rule.account
                )));
            }
        }
        let mut reports = BTreeSet::new();
        for r in &self.reports {
            if !ids.contains(&r.account)
                || invalid_name(&r.provider)
                || month_index(&r.month).is_none()
                || r.response_hash
                    .as_deref()
                    .is_some_and(|h| !valid_response_hash(h))
                || !reports.insert((&r.account, &r.provider, &r.month, &r.response_hash))
            {
                return Err(ConfigError::invalid(format!(
                    "invalid or duplicate report for account {}",
                    r.account
                )));
            }
        }
        Ok(())
    }

    pub fn account_for(&self, machine: &str, event: &UsageEvent) -> Option<&str> {
        let mut best = 0;
        let mut account = None;
        for rule in &self.assignments {
            if rule.machine_id.as_deref().is_some_and(|m| m != machine)
                || rule.tool.is_some_and(|t| t != event.tool)
                || rule
                    .session_id
                    .as_ref()
                    .is_some_and(|s| *s != event.session_id)
                || (rule.provider.is_some() && rule.provider != event.provider)
            {
                continue;
            }
            let score = rule.specificity();
            if score > best {
                best = score;
                account = Some(rule.account.as_str());
            } else if score == best && account != Some(&rule.account) {
                account = None;
            }
        }
        account
    }
}

impl Assignment {
    fn specificity(&self) -> usize {
        [
            self.machine_id.is_some(),
            self.tool.is_some(),
            self.provider.is_some(),
            self.session_id.is_some(),
        ]
        .into_iter()
        .filter(|v| *v)
        .count()
    }
}

impl BillingAccount {
    pub fn actual_spend(&self, month: &str) -> Option<u128> {
        if self.kind == BillingKind::Free {
            return Some(0);
        }
        self.charges
            .iter()
            .filter(|c| {
                c.month == month && matches!(c.kind, ChargeKind::Payment | ChargeKind::TopUp)
            })
            .map(|c| u128::from(c.nanodollars))
            .reduce(u128::saturating_add)
    }

    pub fn effective_cost(&self, month: &str) -> Option<u128> {
        if self.kind == BillingKind::Free {
            return Some(0);
        }
        let fees = self
            .charges
            .iter()
            .filter(|c| {
                c.month == month
                    && matches!(
                        c.kind,
                        ChargeKind::Consumption | ChargeKind::Metered | ChargeKind::Overage
                    )
            })
            .map(|c| u128::from(c.nanodollars))
            .reduce(u128::saturating_add);
        let Some(price) = self
            .prices
            .iter()
            .filter(|p| p.month.as_str() <= month)
            .max_by_key(|p| &p.month)
        else {
            return if self.kind == BillingKind::Subscription {
                None
            } else {
                fees
            };
        };
        let offset = month_index(month)?.checked_sub(month_index(&price.month)?)?;
        monthly_share(
            price.nanodollars,
            price.months,
            offset.checked_rem(price.months)?,
        )
        .map(|share| u128::from(share).saturating_add(fees.unwrap_or_default()))
    }
}

/// Half-open UTC month boundaries for billing and provider reports.
pub fn month_window(month: &str) -> Option<(jiff::Timestamp, jiff::Timestamp)> {
    let next = month_index(month)?.checked_add(1)?;
    let start = format!("{month}-01T00:00:00Z").parse().ok()?;
    let end = format!("{:04}-{:02}-01T00:00:00Z", next / 12, next % 12 + 1)
        .parse()
        .ok()?;
    Some((start, end))
}
