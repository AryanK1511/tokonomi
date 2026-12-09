use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::model::{TokenCounts, Tool};

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ModelRates {
    pub input_micro_per_mtok: u64,
    pub output_micro_per_mtok: u64,
    pub thinking_micro_per_mtok: u64,
    pub cache_read_micro_per_mtok: u64,
    pub cache_write_5m_micro_per_mtok: u64,
    pub cache_write_1h_micro_per_mtok: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct PricingConfig {
    #[serde(default)]
    pub aliases: BTreeMap<String, String>,
    #[serde(default)]
    pub rate_overrides: BTreeMap<String, ModelRates>,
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

pub fn default_price_table() -> BTreeMap<String, ModelRates> {
    let mut table = BTreeMap::new();

    let claude_opus = ModelRates {
        input_micro_per_mtok: 5_000_000,
        output_micro_per_mtok: 25_000_000,
        thinking_micro_per_mtok: 25_000_000,
        cache_read_micro_per_mtok: 500_000,
        cache_write_5m_micro_per_mtok: 6_250_000,
        cache_write_1h_micro_per_mtok: 10_000_000,
    };
    let claude_opus_legacy = ModelRates {
        input_micro_per_mtok: 15_000_000,
        output_micro_per_mtok: 75_000_000,
        thinking_micro_per_mtok: 75_000_000,
        cache_read_micro_per_mtok: 1_500_000,
        cache_write_5m_micro_per_mtok: 18_750_000,
        cache_write_1h_micro_per_mtok: 30_000_000,
    };
    let claude_sonnet = ModelRates {
        input_micro_per_mtok: 3_000_000,
        output_micro_per_mtok: 15_000_000,
        thinking_micro_per_mtok: 15_000_000,
        cache_read_micro_per_mtok: 300_000,
        cache_write_5m_micro_per_mtok: 3_750_000,
        cache_write_1h_micro_per_mtok: 6_000_000,
    };
    let claude_haiku = ModelRates {
        input_micro_per_mtok: 1_000_000,
        output_micro_per_mtok: 5_000_000,
        thinking_micro_per_mtok: 5_000_000,
        cache_read_micro_per_mtok: 100_000,
        cache_write_5m_micro_per_mtok: 1_250_000,
        cache_write_1h_micro_per_mtok: 2_000_000,
    };

    for name in ["claude-opus-5-5", "claude-opus-4-6", "claude-opus-4-5"] {
        table.insert(name.to_owned(), claude_opus);
    }
    for name in ["claude-opus-4-1", "claude-opus-4"] {
        table.insert(name.to_owned(), claude_opus_legacy);
    }
    for name in ["claude-sonnet-4-6", "claude-sonnet-4-5", "claude-sonnet-4"] {
        table.insert(name.to_owned(), claude_sonnet);
    }
    for name in ["claude-haiku-5-5", "claude-haiku-4-5", "claude-3-5-haiku"] {
        table.insert(name.to_owned(), claude_haiku);
    }

    let codex_flagship = ModelRates {
        input_micro_per_mtok: 1_250_000,
        output_micro_per_mtok: 10_000_000,
        thinking_micro_per_mtok: 10_000_000,
        cache_read_micro_per_mtok: 125_000,
        cache_write_5m_micro_per_mtok: 1_250_000,
        cache_write_1h_micro_per_mtok: 1_250_000,
    };
    let codex_mini = ModelRates {
        input_micro_per_mtok: 250_000,
        output_micro_per_mtok: 2_000_000,
        thinking_micro_per_mtok: 2_000_000,
        cache_read_micro_per_mtok: 25_000,
        cache_write_5m_micro_per_mtok: 250_000,
        cache_write_1h_micro_per_mtok: 250_000,
    };
    for name in [
        "gpt-5",
        "gpt-5-codex",
        "gpt-5.1-codex",
        "gpt-5.2-codex",
        "gpt-5.3-codex",
        "codex-auto-review",
    ] {
        table.insert(name.to_owned(), codex_flagship);
    }
    for name in ["gpt-5-mini", "o4-mini"] {
        table.insert(name.to_owned(), codex_mini);
    }

    let gemini_pro = ModelRates {
        input_micro_per_mtok: 1_250_000,
        output_micro_per_mtok: 10_000_000,
        thinking_micro_per_mtok: 10_000_000,
        cache_read_micro_per_mtok: 312_500,
        cache_write_5m_micro_per_mtok: 1_250_000,
        cache_write_1h_micro_per_mtok: 1_250_000,
    };
    let gemini_flash = ModelRates {
        input_micro_per_mtok: 300_000,
        output_micro_per_mtok: 2_500_000,
        thinking_micro_per_mtok: 2_500_000,
        cache_read_micro_per_mtok: 75_000,
        cache_write_5m_micro_per_mtok: 300_000,
        cache_write_1h_micro_per_mtok: 300_000,
    };
    for name in [
        "gemini-2.5-pro",
        "gemini-3-pro",
        "gemini-3.1-pro",
        "gemini-4-neon",
    ] {
        table.insert(name.to_owned(), gemini_pro);
    }
    for name in ["gemini-2.5-flash", "gemini-3-flash"] {
        table.insert(name.to_owned(), gemini_flash);
    }

    table
}

pub fn resolve_model_alias<'a>(model: &'a str, aliases: &'a BTreeMap<String, String>) -> &'a str {
    let mut visited = BTreeSet::new();
    let mut current = model;
    for _ in 0..=aliases.len() {
        if !visited.insert(current) {
            break;
        }
        match aliases.get(current) {
            Some(next) => current = next.as_str(),
            None => break,
        }
    }
    current
}

pub fn lookup_rates(model: &str, config: &PricingConfig) -> Option<ModelRates> {
    let resolved = resolve_model_alias(model, &config.aliases);
    if let Some(rates) = config.rate_overrides.get(resolved) {
        return Some(*rates);
    }
    default_price_table().get(resolved).copied()
}

pub fn price_tokens(tokens: &TokenCounts, rates: &ModelRates) -> u64 {
    let picodollars = u128::from(tokens.input_tokens)
        .saturating_mul(u128::from(rates.input_micro_per_mtok))
        .saturating_add(
            u128::from(tokens.output_tokens)
                .saturating_mul(u128::from(rates.output_micro_per_mtok)),
        )
        .saturating_add(
            u128::from(tokens.thinking_tokens)
                .saturating_mul(u128::from(rates.thinking_micro_per_mtok)),
        )
        .saturating_add(
            u128::from(tokens.cache_read_tokens)
                .saturating_mul(u128::from(rates.cache_read_micro_per_mtok)),
        )
        .saturating_add(
            u128::from(tokens.cache_write_5m_tokens)
                .saturating_mul(u128::from(rates.cache_write_5m_micro_per_mtok)),
        )
        .saturating_add(
            u128::from(tokens.cache_write_1h_tokens)
                .saturating_mul(u128::from(rates.cache_write_1h_micro_per_mtok)),
        );
    let rounded = picodollars.saturating_add(500) / 1_000;
    u64::try_from(rounded).unwrap_or(u64::MAX)
}

pub fn compute_roi_bps(api_cost_nanodollars: u64, plan_price_nanodollars: u64) -> Option<u64> {
    if plan_price_nanodollars == 0 {
        return None;
    }
    let numerator = u128::from(api_cost_nanodollars).saturating_mul(10_000);
    let bps = numerator / u128::from(plan_price_nanodollars);
    Some(u64::try_from(bps).unwrap_or(u64::MAX))
}

pub fn price_summaries(summaries: &[ModelUsageSummary], config: &PricingConfig) -> PricingReport {
    let defaults = default_price_table();
    let mut grouped: BTreeMap<(Tool, String), (TokenCounts, u64)> = BTreeMap::new();
    let mut tools_present = BTreeSet::new();

    for summary in summaries {
        tools_present.insert(summary.tool);
        let resolved = resolve_model_alias(&summary.model, &config.aliases).to_owned();
        let entry = grouped
            .entry((summary.tool, resolved))
            .or_insert_with(|| (TokenCounts::default(), 0));
        entry.0 = entry.0.saturating_add(&summary.tokens);
        entry.1 = entry.1.saturating_add(summary.event_count);
    }

    let mut report = PricingReport::default();
    for tool in &tools_present {
        report.cost_by_tool.entry(*tool).or_insert(0);
    }

    for ((tool, resolved_model), (tokens, event_count)) in grouped {
        let rates = config
            .rate_overrides
            .get(&resolved_model)
            .copied()
            .or_else(|| defaults.get(&resolved_model).copied());

        match rates {
            Some(rates) => {
                let cost = price_tokens(&tokens, &rates);
                report.total_cost_nanodollars = report.total_cost_nanodollars.saturating_add(cost);
                let tool_entry = report.cost_by_tool.entry(tool).or_insert(0);
                *tool_entry = tool_entry.saturating_add(cost);
                let model_entry = report.cost_by_model.entry(resolved_model).or_insert(0);
                *model_entry = model_entry.saturating_add(cost);
            }
            None => {
                report.unpriced_models.insert(resolved_model);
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

pub fn format_usd_from_nanodollars(nanodollars: u64) -> String {
    let total_cents = u128::from(nanodollars).saturating_add(5_000_000) / 10_000_000;
    let dollars = total_cents / 100;
    let cents = total_cents % 100;
    format!("${dollars}.{cents:02}")
}
