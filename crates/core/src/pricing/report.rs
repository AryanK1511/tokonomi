use std::collections::{BTreeMap, BTreeSet};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::model::{TokenCounts, Tool, UsageEvent};

use super::catalog::PriceCatalog;
use super::cost::{event_picodollars, price_tokens, round_picodollars_to_nanodollars};
use super::lookup::{RateLookup, lookup_rate_card};
use super::roi::compute_roi_bps;

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct PricingConfig {
    #[serde(default)]
    pub plan_prices_nanodollars: BTreeMap<Tool, u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ModelUsageSummary {
    pub tool: Tool,
    pub model: String,
    pub tokens: TokenCounts,
    pub event_count: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct PricingReport {
    pub total_cost_nanodollars: u64,
    pub cost_by_tool: BTreeMap<Tool, u64>,
    pub cost_by_model: BTreeMap<String, u64>,
    pub roi_bps_by_tool: BTreeMap<Tool, Option<u64>>,
    pub overall_roi_bps: Option<u64>,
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

pub fn price_events(
    events: &[UsageEvent],
    catalog: &impl RateLookup,
    config: &PricingConfig,
) -> PricingReport {
    price_components(events, catalog, config).0
}

fn price_components(
    events: &[UsageEvent],
    catalog: &impl RateLookup,
    config: &PricingConfig,
) -> (PricingReport, BTreeMap<Tool, u128>) {
    let mut report = PricingReport::default();
    let mut tools_present = BTreeSet::new();
    let mut total_picos: u128 = 0;
    let mut tool_picos: BTreeMap<Tool, u128> = BTreeMap::new();
    let mut model_picos: BTreeMap<String, u128> = BTreeMap::new();
    let mut rates = BTreeMap::new();
    let mut resolve = |model| *rates.entry(model).or_insert_with(|| catalog.rate(model));

    for event in events {
        tools_present.insert(event.tool);
        tool_picos.entry(event.tool).or_insert(0);

        let card = resolve(event.model.as_str()).or_else(|| {
            if event.tool != Tool::Codex || event.model != "codex-auto-review" {
                return None;
            }
            let target = auto_review_model(event.timestamp);
            let rate = resolve(target)?;
            let count = report
                .auto_review_estimates
                .entry(target.to_owned())
                .or_default();
            *count = count.saturating_add(1);
            Some(rate)
        });
        match card {
            Some(card) => {
                let picos = event_picodollars(&event.tokens, card);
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

    let mut total_plan_nanodollars: u64 = 0;
    let mut all_tools = tools_present;
    for tool in config.plan_prices_nanodollars.keys() {
        all_tools.insert(*tool);
    }
    for tool in all_tools {
        let cost = report.cost_by_tool.get(&tool).copied().unwrap_or(0);
        let plan = config
            .plan_prices_nanodollars
            .get(&tool)
            .copied()
            .unwrap_or(0);
        if report.cost_by_tool.contains_key(&tool) || plan > 0 {
            report
                .roi_bps_by_tool
                .insert(tool, compute_roi_bps(cost, plan));
        }
        total_plan_nanodollars = total_plan_nanodollars.saturating_add(plan);
    }

    report.overall_roi_bps = compute_roi_bps(report.total_cost_nanodollars, total_plan_nanodollars);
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

pub fn grouped_prices<'a, K: Ord + Clone + 'a>(
    groups: impl Iterator<Item = (&'a K, &'a [UsageEvent])>,
    catalog: &impl RateLookup,
    total: u64,
) -> BTreeMap<K, GroupCost> {
    let mut components = BTreeMap::new();
    let mut totals = BTreeMap::new();
    for (key, events) in groups {
        let (report, tools) = price_components(events, catalog, &PricingConfig::default());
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

pub fn price_summaries(
    summaries: &[ModelUsageSummary],
    catalog: &PriceCatalog,
    config: &PricingConfig,
) -> PricingReport {
    let mut grouped: BTreeMap<(Tool, String), (TokenCounts, u64)> = BTreeMap::new();
    let mut tools_present = BTreeSet::new();

    for summary in summaries {
        tools_present.insert(summary.tool);
        let entry = grouped
            .entry((summary.tool, summary.model.clone()))
            .or_insert_with(|| (TokenCounts::default(), 0));
        entry.0 = entry.0.saturating_add(&summary.tokens);
        entry.1 = entry.1.saturating_add(summary.event_count);
    }

    let mut report = PricingReport::default();
    for tool in &tools_present {
        report.cost_by_tool.entry(*tool).or_insert(0);
    }

    for ((tool, model), (tokens, event_count)) in grouped {
        match lookup_rate_card(&model, catalog) {
            Some(card) => {
                let cost = price_tokens(&tokens, &card.base);
                report.total_cost_nanodollars = report.total_cost_nanodollars.saturating_add(cost);
                let tool_entry = report.cost_by_tool.entry(tool).or_insert(0);
                *tool_entry = tool_entry.saturating_add(cost);
                let model_entry = report.cost_by_model.entry(model).or_insert(0);
                *model_entry = model_entry.saturating_add(cost);
            }
            None => report.missing_price(tool, model, event_count),
        }
    }

    let mut total_plan_nanodollars: u64 = 0;
    let mut all_tools = tools_present;
    for tool in config.plan_prices_nanodollars.keys() {
        all_tools.insert(*tool);
    }
    for tool in all_tools {
        let cost = report.cost_by_tool.get(&tool).copied().unwrap_or(0);
        let plan = config
            .plan_prices_nanodollars
            .get(&tool)
            .copied()
            .unwrap_or(0);
        if report.cost_by_tool.contains_key(&tool) || plan > 0 {
            report
                .roi_bps_by_tool
                .insert(tool, compute_roi_bps(cost, plan));
        }
        total_plan_nanodollars = total_plan_nanodollars.saturating_add(plan);
    }

    report.overall_roi_bps = compute_roi_bps(report.total_cost_nanodollars, total_plan_nanodollars);
    report
}
