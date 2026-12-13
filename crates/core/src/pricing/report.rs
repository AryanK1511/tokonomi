use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::model::{TokenCounts, Tool, UsageEvent};

use super::catalog::{PriceCatalog, bundled_price_catalog};
use super::cost::{event_picodollars, price_tokens, round_picodollars_to_nanodollars};
use super::lookup::lookup_rate_card;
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
    pub unpriced_models: BTreeSet<String>,
    pub unpriced_events: u64,
}

pub fn price_events(
    events: &[UsageEvent],
    catalog: &PriceCatalog,
    config: &PricingConfig,
) -> PricingReport {
    let mut report = PricingReport::default();
    let mut tools_present = BTreeSet::new();
    let mut total_picos: u128 = 0;
    let mut tool_picos: BTreeMap<Tool, u128> = BTreeMap::new();
    let mut model_picos: BTreeMap<String, u128> = BTreeMap::new();

    for event in events {
        tools_present.insert(event.tool);
        tool_picos.entry(event.tool).or_insert(0);

        match lookup_rate_card(&event.model, catalog) {
            Some(card) => {
                let picos = event_picodollars(&event.tokens, card);
                total_picos = total_picos.saturating_add(picos);
                let t_entry = tool_picos.entry(event.tool).or_insert(0);
                *t_entry = t_entry.saturating_add(picos);
                let m_entry = model_picos.entry(event.model.clone()).or_insert(0);
                *m_entry = m_entry.saturating_add(picos);
            }
            None => {
                report.unpriced_models.insert(event.model.clone());
                report.unpriced_events = report.unpriced_events.saturating_add(1);
            }
        }
    }

    report.total_cost_nanodollars = round_picodollars_to_nanodollars(total_picos);
    for (tool, picos) in tool_picos {
        report
            .cost_by_tool
            .insert(tool, round_picodollars_to_nanodollars(picos));
    }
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
    report
}

pub fn price_summaries(summaries: &[ModelUsageSummary], config: &PricingConfig) -> PricingReport {
    let catalog = bundled_price_catalog();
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
        match lookup_rate_card(&model, &catalog) {
            Some(card) => {
                let cost = price_tokens(&tokens, &card.base);
                report.total_cost_nanodollars = report.total_cost_nanodollars.saturating_add(cost);
                let tool_entry = report.cost_by_tool.entry(tool).or_insert(0);
                *tool_entry = tool_entry.saturating_add(cost);
                let model_entry = report.cost_by_model.entry(model).or_insert(0);
                *model_entry = model_entry.saturating_add(cost);
            }
            None => {
                report.unpriced_models.insert(model);
                report.unpriced_events = report.unpriced_events.saturating_add(event_count);
            }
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
