use std::collections::{BTreeMap, BTreeSet};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::model::{Tool, UsageEvent};

use super::cost::{event_picodollars, round_picodollars_to_nanodollars};
use super::lookup::RateLookup;
use super::rates::RateCard;

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct PricingReport {
    pub total_cost_nanodollars: u64,
    pub cost_by_tool: BTreeMap<Tool, u64>,
    pub cost_by_model: BTreeMap<String, u64>,
    #[serde(default)]
    pub auto_review_estimates: BTreeMap<String, u64>,
    pub unpriced_models: BTreeSet<String>,
    pub unpriced_events: u64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub unpriced_by_tool: BTreeMap<Tool, u64>,
}

impl PricingReport {
    fn missing_price(&mut self, tool: Tool, model: String, count: u64) {
        self.unpriced_models.insert(model);
        self.unpriced_events = self.unpriced_events.saturating_add(count);
        let tool_count = self.unpriced_by_tool.entry(tool).or_default();
        *tool_count = tool_count.saturating_add(count);
    }
}

fn auto_review_model(timestamp: Timestamp) -> &'static str {
    use jiff::{civil::date, tz::TimeZone};
    let day = TimeZone::UTC.to_datetime(timestamp).date();
    [
        (date(2026, 7, 30), "gpt-5.6-luna"),
        (date(2026, 3, 5), "gpt-5.4"),
        (date(2026, 2, 5), "gpt-5.3-codex"),
        (date(2025, 12, 11), "gpt-5.2-codex"),
        (date(2025, 11, 13), "gpt-5.1-codex"),
        (date(2025, 9, 15), "gpt-5-codex"),
    ]
    .into_iter()
    .find_map(|(start, model)| (day >= start).then_some(model))
    .unwrap_or("gpt-5")
}

pub fn price_events<'a>(
    events: impl IntoIterator<Item = &'a UsageEvent>,
    catalog: &impl RateLookup,
) -> PricingReport {
    price_components(events, catalog).0
}

pub(crate) struct EventPrices<'c, 'm, C> {
    catalog: &'c C,
    rates: BTreeMap<&'m str, Option<&'c RateCard>>,
}

impl<'c, 'm, C: RateLookup> EventPrices<'c, 'm, C> {
    pub(crate) fn new(catalog: &'c C) -> Self {
        Self {
            catalog,
            rates: BTreeMap::new(),
        }
    }

    fn rate(&mut self, model: &'m str) -> Option<&'c RateCard> {
        *self
            .rates
            .entry(model)
            .or_insert_with(|| self.catalog.rate(model))
    }

    pub(crate) fn picodollars(
        &mut self,
        event: &'m UsageEvent,
    ) -> Option<(u128, Option<&'static str>)> {
        let (card, fallback) = if let Some(rate) = self.rate(&event.model) {
            (rate, None)
        } else if event.tool == Tool::Codex && event.model == "codex-auto-review" {
            let target = auto_review_model(event.timestamp);
            (self.rate(target)?, Some(target))
        } else {
            return None;
        };
        Some((event_picodollars(&event.tokens, card), fallback))
    }
}

fn price_components<'a>(
    events: impl IntoIterator<Item = &'a UsageEvent>,
    catalog: &impl RateLookup,
) -> (PricingReport, BTreeMap<Tool, u128>) {
    let mut report = PricingReport::default();
    let mut total_picos: u128 = 0;
    let mut tool_picos: BTreeMap<Tool, u128> = BTreeMap::new();
    let mut model_picos: BTreeMap<String, u128> = BTreeMap::new();
    let mut prices = EventPrices::new(catalog);
    for event in events {
        tool_picos.entry(event.tool).or_default();

        match prices.picodollars(event) {
            Some((picos, fallback)) => {
                if let Some(target) = fallback {
                    let count = report
                        .auto_review_estimates
                        .entry(target.to_owned())
                        .or_default();
                    *count = count.saturating_add(1);
                }
                total_picos = total_picos.saturating_add(picos);
                let t_entry = tool_picos.entry(event.tool).or_insert(0);
                *t_entry = t_entry.saturating_add(picos);
                let m_entry = model_picos.entry(event.model.clone()).or_insert(0);
                *m_entry = m_entry.saturating_add(picos);
            }
            None => report.missing_price(event.tool, event.model.clone(), 1),
        }
    }

    report.total_cost_nanodollars = round_picodollars_to_nanodollars(total_picos);
    report.cost_by_tool = allocate(&tool_picos, report.total_cost_nanodollars);
    for (model, picos) in model_picos {
        report
            .cost_by_model
            .insert(model, round_picodollars_to_nanodollars(picos));
    }

    (report, tool_picos)
}

// Round once per report. Divide that integer first among rows, then among their Tools.
// Using sorted keys as the final tie-breaker keeps the result independent of event order.
fn allocate<K: Ord + Clone>(picos: &BTreeMap<K, u128>, target: u64) -> BTreeMap<K, u64> {
    let mut remaining = target;
    let mut amounts = BTreeMap::new();
    let mut fractions = Vec::new();
    for (key, amount) in picos {
        let floor = remaining.min(u64::try_from(amount / 1000).unwrap_or(u64::MAX));
        amounts.insert(key.clone(), floor);
        remaining -= floor;
        fractions.push((std::cmp::Reverse(amount % 1000), key));
    }
    fractions.sort_unstable();
    for (_, key) in fractions {
        if remaining == 0 {
            break;
        }
        if let Some(value) = amounts.get_mut(key) {
            *value += 1;
            remaining -= 1;
        }
    }
    amounts
}

#[derive(Debug)]
pub struct GroupCost {
    pub unpriced_events: u64,
    pub total_nanodollars: u64,
    pub by_tool: BTreeMap<Tool, u64>,
}

pub fn grouped_prices<'a, K: Ord + Clone + 'a, E: IntoIterator<Item = &'a UsageEvent>>(
    groups: impl Iterator<Item = (&'a K, E)>,
    catalog: &impl RateLookup,
    total: u64,
) -> BTreeMap<K, GroupCost> {
    let mut components = BTreeMap::new();
    let mut totals = BTreeMap::new();
    for (key, events) in groups {
        let (report, tools) = price_components(events, catalog);
        totals.insert(
            key.clone(),
            tools.values().copied().fold(0, u128::saturating_add),
        );
        components.insert(key.clone(), (tools, report.unpriced_events));
    }
    let allocated = allocate(&totals, total);
    components
        .into_iter()
        .map(|(key, (tools, unpriced_events))| {
            let amount = allocated[&key];
            (
                key,
                GroupCost {
                    unpriced_events,
                    total_nanodollars: amount,
                    by_tool: allocate(&tools, amount),
                },
            )
        })
        .collect()
}
