use std::collections::BTreeMap;

use serde::Serialize;

use super::{Attribution, ReportingMonth, attribution, monthly_share};
use crate::config::{SubscriptionPeriod, TokonomiConfig};
use crate::model::{BillingMethod, UsageEvent};
use crate::pricing::{EventPrices, RateLookup, period_roi_bps, round_picodollars_to_nanodollars};

#[derive(Debug, Default, Serialize)]
pub struct Spend {
    pub actual_spend_nanodollars: Option<u128>,
    pub estimated_api_spend_nanodollars: Option<u64>,
    pub unknown_billing_tokens: u64,
    pub unassigned_tokens: u64,
    pub unpriced_api_events: u64,
}

#[derive(Debug, Serialize)]
pub struct SubscriptionTotals {
    pub tokens: u64,
    pub unpriced_events: u64,
    pub effective_cost_nanodollars: Option<u128>,
    pub api_value_nanodollars: Option<u64>,
    pub roi_bps: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct SubscriptionSummary {
    pub id: String,
    pub provider: String,
    pub plan: String,
    pub include_in_roi: bool,
    #[serde(flatten)]
    pub totals: SubscriptionTotals,
}

#[derive(Debug)]
pub struct BillingReport {
    pub subscriptions: Vec<SubscriptionSummary>,
    pub overall: SubscriptionTotals,
    pub spend: Spend,
}

#[derive(Default)]
struct Usage {
    tokens: u64,
    unpriced: u64,
    picodollars: u128,
}

impl Usage {
    fn record(&mut self, tokens: u64, cost: Option<u128>) {
        self.tokens = self.tokens.saturating_add(tokens);
        if let Some(cost) = cost {
            self.picodollars = self.picodollars.saturating_add(cost);
        } else {
            self.unpriced = self.unpriced.saturating_add(1);
        }
    }

    fn totals(self, effective_cost: Option<u128>, included: bool) -> SubscriptionTotals {
        let value =
            (self.unpriced == 0).then(|| round_picodollars_to_nanodollars(self.picodollars));
        SubscriptionTotals {
            tokens: self.tokens,
            unpriced_events: self.unpriced,
            effective_cost_nanodollars: effective_cost,
            api_value_nanodollars: value,
            roi_bps: value
                .zip(effective_cost)
                .filter(|_| included)
                .and_then(|(amount, fee)| period_roi_bps(amount, fee)),
        }
    }
}

fn collect_spend<'e>(
    config: &TokonomiConfig,
    catalog: &impl RateLookup,
    events: impl IntoIterator<Item = (&'e str, &'e UsageEvent)>,
    mut record: impl FnMut(Attribution<'_>, u64, Option<u128>),
) -> Spend {
    let mut prices = EventPrices::new(catalog);
    let mut spend = Spend::default();
    let mut estimate = None::<u128>;
    for (machine_id, event) in events {
        let source = attribution(config, machine_id, event);
        let tokens = event.tokens.total();
        let cost = prices.picodollars(event).map(|(amount, _)| amount);
        if let Some(charge) = event.actual_spend_nanodollars {
            let sum = spend.actual_spend_nanodollars.get_or_insert(0);
            *sum = sum.saturating_add(u128::from(charge));
        }
        if source.method == Some(BillingMethod::Api) {
            if event.actual_spend_nanodollars.is_none() {
                if let Some(amount) = cost {
                    let sum = estimate.get_or_insert(0);
                    *sum = sum.saturating_add(amount);
                } else {
                    spend.unpriced_api_events = spend.unpriced_api_events.saturating_add(1);
                }
            }
        } else if source.subscription_id.is_none() {
            spend.unassigned_tokens = spend.unassigned_tokens.saturating_add(tokens);
            if source.method.is_none() {
                spend.unknown_billing_tokens = spend.unknown_billing_tokens.saturating_add(tokens);
            }
        }
        record(source, tokens, cost);
    }
    if spend.unpriced_api_events == 0 {
        spend.estimated_api_spend_nanodollars = estimate.map(round_picodollars_to_nanodollars);
    }
    spend
}

pub fn spend<'e>(
    config: &TokonomiConfig,
    catalog: &impl RateLookup,
    events: impl IntoIterator<Item = (&'e str, &'e UsageEvent)>,
) -> Spend {
    collect_spend(config, catalog, events, |_, _, _| {})
}

pub fn monthly_report<'e>(
    config: &TokonomiConfig,
    catalog: &impl RateLookup,
    month: &ReportingMonth,
    events: impl IntoIterator<Item = (&'e str, &'e UsageEvent)>,
) -> BillingReport {
    let mut usage: BTreeMap<&str, Usage> = config
        .subscriptions
        .iter()
        .map(|s| (s.id.as_str(), Usage::default()))
        .collect();
    let events = events
        .into_iter()
        .filter(|(_, event)| event.timestamp >= month.start && event.timestamp <= month.through);
    let spend = collect_spend(config, catalog, events, |source, tokens, cost| {
        if let Some(group) = source.subscription_id.and_then(|id| usage.get_mut(id)) {
            group.record(tokens, cost);
        }
    });

    let mut overall = Usage::default();
    let mut fees = None::<u128>;
    let mut subscriptions = Vec::with_capacity(config.subscriptions.len());
    for plan in &config.subscriptions {
        let group = usage.remove(plan.id.as_str()).unwrap_or_default();
        let price = match plan.period {
            SubscriptionPeriod::Monthly => plan.price(),
            SubscriptionPeriod::Annual => {
                monthly_share(plan.price(), 12, month.index).unwrap_or_default()
            }
        };
        if plan.include_in_roi {
            fees = Some(fees.unwrap_or_default().saturating_add(u128::from(price)));
            overall.tokens = overall.tokens.saturating_add(group.tokens);
            overall.unpriced = overall.unpriced.saturating_add(group.unpriced);
            overall.picodollars = overall.picodollars.saturating_add(group.picodollars);
        }
        subscriptions.push(SubscriptionSummary {
            id: plan.id.clone(),
            provider: plan.provider.clone(),
            plan: plan.plan.clone(),
            include_in_roi: plan.include_in_roi,
            totals: group.totals(Some(u128::from(price)), plan.include_in_roi),
        });
    }
    BillingReport {
        subscriptions,
        overall: overall.totals(fees, true),
        spend,
    }
}
