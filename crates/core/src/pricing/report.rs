use std::collections::{BTreeMap, BTreeSet};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::model::{TokenCounts, Tool, UsageEvent};

use super::{
    cost::{BUCKETS, counts, round_picodollars_to_nanodollars, tiers},
    lookup::{Observation, RateLookup},
    rates::MISSING,
};
use ts_rs::TS;

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PricingDetails {
    #[ts(type = r#""complete" | "partial" | "unavailable""#)]
    pub status: String,
    #[ts(type = "number")]
    pub last_checked_at_us: i64,
    #[ts(type = "Record<string, number | bigint | null>")]
    pub components: BTreeMap<String, Option<u64>>,
    #[ts(type = "Record<string, number | bigint>")]
    pub missing_tokens: BTreeMap<String, u64>,
    #[ts(optional, type = "Record<string, Record<string, number | bigint>>")]
    pub missing_by_model: Option<BTreeMap<String, BTreeMap<String, u64>>>,
    pub rates: Vec<AppliedRate>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AppliedRate {
    pub model: String,
    #[ts(optional)]
    pub provider: Option<String>,
    pub source: String,
    pub tier: String,
    pub estimated: bool,
    #[ts(type = "number")]
    pub observed_at_us: i64,
    #[ts(type = "Record<string, number | bigint | null>")]
    pub micro_per_mtok: BTreeMap<String, Option<u64>>,
}
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct PricingReport {
    #[serde(default)]
    pub pricing: PricingDetails,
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
    price_components(events, catalog, |_, _| {}).0
}

type ModelKey<'a> = (&'a str, Option<&'a str>);
struct EventPrices<'a, 'm, C> {
    catalog: &'a C,
    rates: BTreeMap<ModelKey<'m>, Vec<Observation>>,
}

impl<'m, C: RateLookup> EventPrices<'_, 'm, C> {
    fn resolve(&mut self, event: &'m UsageEvent) -> Option<(&Observation, Option<&'static str>)> {
        let provider = event.provider.as_deref();
        let key = (event.model.as_str(), provider);
        let series = self
            .rates
            .entry(key)
            .or_insert_with(|| self.catalog.observations(key.0, provider));
        let (series, fallback) =
            if series.is_empty() && event.tool == Tool::Codex && event.model == "codex-auto-review"
            {
                let target = auto_review_model(event.timestamp);
                (
                    &*self
                        .rates
                        .entry((target, provider))
                        .or_insert_with(|| self.catalog.observations(target, provider)),
                    Some(target),
                )
            } else {
                (self.rates.get(&key)?, None)
            };
        let index = series
            .partition_point(|r| r.observed_at_us <= event.timestamp.as_microsecond())
            .saturating_sub(1);
        Some((series.get(index)?, fallback))
    }
}

#[derive(Debug, Default)]
pub struct BreakdownCost {
    pub tokens: TokenCounts,
    pub event_count: u64,
    pub is_fallback: bool,
    picos: u128,
    known: bool,
    missing: bool,
}

impl BreakdownCost {
    pub fn nanodollars(&self) -> u64 {
        round_picodollars_to_nanodollars(self.picos)
    }

    pub fn status(&self) -> &'static str {
        pricing_status(self.known, self.missing)
    }
}

fn pricing_status(known: bool, missing: bool) -> &'static str {
    match (known, missing) {
        (_, false) => "complete",
        (true, true) => "partial",
        (false, true) => "unavailable",
    }
}

#[derive(Default)]
struct ResponseCost {
    picos: u128,
    known: bool,
    missing: bool,
    fallback: bool,
}

/// Price each response once and round each group's exact sum independently.
pub fn price_events_by<'a, K: Ord>(
    events: impl IntoIterator<Item = &'a UsageEvent>,
    catalog: &impl RateLookup,
    key: impl Fn(&'a UsageEvent) -> K,
) -> (PricingReport, BTreeMap<K, BreakdownCost>) {
    let mut groups = BTreeMap::<K, BreakdownCost>::new();
    let (report, _) = price_components(events, catalog, |event, cost| {
        let group = groups.entry(key(event)).or_default();
        group.tokens = group.tokens.saturating_add(&event.tokens);
        group.event_count = group.event_count.saturating_add(1);
        group.is_fallback |= cost.fallback;
        group.known |= cost.known;
        group.missing |= cost.missing;
        group.picos = group.picos.saturating_add(cost.picos);
    });
    (report, groups)
}

fn price_components<'a>(
    events: impl IntoIterator<Item = &'a UsageEvent>,
    catalog: &impl RateLookup,
    mut record: impl FnMut(&'a UsageEvent, ResponseCost),
) -> (PricingReport, BTreeMap<Tool, u128>) {
    let mut report = PricingReport::default();
    let mut tool_picos = BTreeMap::<Tool, u128>::new();
    let mut model_picos = BTreeMap::<String, u128>::new();
    let mut parts = [0u128; 6];
    let mut priced = [false; 6];
    let mut missing = BTreeMap::<&str, [u64; 6]>::new();
    let mut applied = BTreeMap::new();
    let mut prices = EventPrices {
        catalog,
        rates: BTreeMap::new(),
    };
    for event in events {
        let by_tool = tool_picos.entry(event.tool).or_default();
        let Some((rate, fallback)) = prices.resolve(event) else {
            report.missing_price(event.tool, event.model.clone(), 1);
            let entry = missing.entry(&event.model).or_default();
            for (counter, n) in entry.iter_mut().zip(counts(&event.tokens)) {
                *counter = counter.saturating_add(n);
            }
            record(
                event,
                ResponseCost {
                    missing: counts(&event.tokens) != [0; 6],
                    ..ResponseCost::default()
                },
            );
            continue;
        };
        if let Some(target) = fallback {
            let count = report
                .auto_review_estimates
                .entry(target.into())
                .or_default();
            *count = count.saturating_add(1);
        }
        let estimated =
            fallback.is_some() || rate.observed_at_us > event.timestamp.as_microsecond();
        let model = fallback.map_or(event.model.as_str(), |v| v);
        let mut cost = ResponseCost {
            fallback: fallback.is_some(),
            ..ResponseCost::default()
        };
        for (tier, amounts, rates) in tiers(&event.tokens, &rate.card) {
            if amounts == [0; 6] {
                continue;
            }
            let key = (
                model,
                event.provider.as_deref(),
                tier,
                rate.observed_at_us,
                estimated,
            );
            applied.entry(key).or_insert_with(|| AppliedRate {
                model: model.into(),
                provider: event.provider.clone(),
                tier: tier.into(),
                estimated,
                source: rate.source.clone(),
                observed_at_us: rate.observed_at_us,
                micro_per_mtok: BUCKETS
                    .into_iter()
                    .zip(rates.values())
                    .map(|(k, v)| (k.into(), (v != MISSING).then_some(v)))
                    .collect(),
            });
            for (i, (n, price)) in amounts.into_iter().zip(rates.values()).enumerate() {
                if n == 0 {
                    continue;
                }
                if price == MISSING {
                    let counter = &mut missing.entry(&event.model).or_default()[i];
                    *counter = counter.saturating_add(n);
                    cost.missing = true;
                } else {
                    let amount = u128::from(n) * u128::from(price);
                    priced[i] = true;
                    parts[i] = parts[i].saturating_add(amount);
                    cost.known = true;
                    cost.picos = cost.picos.saturating_add(amount);
                }
            }
        }
        if cost.missing {
            report.missing_price(event.tool, event.model.clone(), 1);
        }
        *by_tool = by_tool.saturating_add(cost.picos);
        let by_model = model_picos.entry(event.model.clone()).or_default();
        *by_model = by_model.saturating_add(cost.picos);
        record(event, cost);
    }
    report.total_cost_nanodollars =
        round_picodollars_to_nanodollars(parts.into_iter().fold(0, u128::saturating_add));
    report.cost_by_tool = allocate(&tool_picos, report.total_cost_nanodollars);
    report.cost_by_model = allocate(&model_picos, report.total_cost_nanodollars);
    let details = &mut report.pricing;
    details.rates = applied.into_values().collect();
    details.last_checked_at_us = catalog.checked_at();
    for (model, amounts) in missing {
        for (name, n) in BUCKETS.into_iter().zip(amounts).filter(|(_, n)| *n > 0) {
            let counter = details.missing_tokens.entry(name.into()).or_default();
            *counter = counter.saturating_add(n);
            details
                .missing_by_model
                .get_or_insert_default()
                .entry(model.into())
                .or_default()
                .insert(name.into(), n);
        }
    }
    details.status =
        pricing_status(priced.contains(&true), !details.missing_tokens.is_empty()).into();
    let split = allocate(
        &BTreeMap::from_iter(BUCKETS.into_iter().zip(parts)),
        report.total_cost_nanodollars,
    );
    for (i, name) in BUCKETS.into_iter().enumerate() {
        let known = priced[i] || !details.missing_tokens.contains_key(name);
        details
            .components
            .insert(name.into(), known.then_some(split[name]));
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
        let (report, tools) = price_components(events, catalog, |_, _| {});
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pricing::{ModelRates, PriceCatalog, RateCard};

    // Covers: R-CLI-2 R-PR-5 R-PR-10 R-PR-12
    #[test]
    fn single_pass_matches_independent_group_totals() -> Result<(), Box<dyn std::error::Error>> {
        let mut catalog = PriceCatalog::default();
        catalog.models.insert(
            "gpt-5".into(),
            RateCard {
                base: ModelRates {
                    input_micro_per_mtok: 499,
                    ..ModelRates::default()
                },
                ..RateCard::default()
            },
        );
        let event = UsageEvent {
            timestamp: "2025-08-02T00:00:00Z".parse()?,
            tool: Tool::Codex,
            model: "codex-auto-review".into(),
            tokens: TokenCounts {
                input_tokens: 1,
                ..TokenCounts::default()
            },
            event_id: "a".into(),
            session_id: "s".into(),
            is_subagent: false,
            subagent_id: None,
            project: None,
            parent_session_id: None,
            provider: None,
            response_hash: None,
            actual_spend_nanodollars: None,
            billing_observed_us: None,
        };
        let unknown = UsageEvent {
            event_id: "c".into(),
            model: "unknown".into(),
            ..event.clone()
        };
        let events = [
            event.clone(),
            UsageEvent {
                event_id: "b".into(),
                ..event
            },
            unknown,
        ];
        let (report, groups) = price_events_by(&events, &catalog, |e| e.model.as_str());
        assert_eq!(report, price_events(&events, &catalog));
        assert_eq!(report.total_cost_nanodollars, 1);
        assert_eq!(report.pricing.status, "partial");
        assert_eq!(groups["codex-auto-review"].status(), "complete");
        assert_eq!(groups["unknown"].status(), "unavailable");

        let (_, by_tool) = price_events_by(&events, &catalog, |e| e.tool);
        let mixed = &by_tool[&Tool::Codex];
        assert_eq!(mixed.status(), "partial");
        assert!(mixed.is_fallback);
        assert_eq!(mixed.event_count, 3);
        assert_eq!(mixed.nanodollars(), 1);

        // Hub allocations must retain the unpriced group and reconcile with the report.
        let split = [("priced", &events[..2]), ("unknown", &events[2..])];
        let allocated = grouped_prices(
            split.iter().map(|(key, rows)| (key, *rows)),
            &catalog,
            report.total_cost_nanodollars,
        );
        assert_eq!(allocated["priced"].total_nanodollars, 1);
        assert_eq!(allocated["priced"].by_tool[&Tool::Codex], 1);
        assert_eq!(allocated["unknown"].total_nanodollars, 0);
        assert_eq!(allocated["unknown"].unpriced_events, 1);

        for (model, group) in groups {
            let expected = price_events(events.iter().filter(|e| e.model == model), &catalog);
            assert_eq!(group.nanodollars(), expected.total_cost_nanodollars);
            assert_eq!(group.status(), expected.pricing.status);
            assert_eq!(
                group.is_fallback,
                !expected.auto_review_estimates.is_empty()
            );
            assert_eq!(group.tokens.input_tokens, group.event_count);
        }
        Ok(())
    }
}
