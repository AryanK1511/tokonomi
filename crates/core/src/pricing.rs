use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::model::{TokenCounts, Tool, UsageEvent};

pub const LONG_CONTEXT_THRESHOLD_TOKENS: u64 = 200_000;

const BUNDLED_CATALOG_JSON: &str = include_str!("bundled_pricing.json");

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ModelRates {
    pub input_micro_per_mtok: u64,
    pub output_micro_per_mtok: u64,
    pub thinking_micro_per_mtok: u64,
    pub cache_read_micro_per_mtok: u64,
    pub cache_write_5m_micro_per_mtok: u64,
    pub cache_write_1h_micro_per_mtok: u64,
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TierMode {
    #[default]
    WholeRequest,
    Marginal,
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct RateCard {
    pub base: ModelRates,
    #[serde(default)]
    pub above_200k: Option<ModelRates>,
    #[serde(default)]
    pub tier_mode: TierMode,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct PriceCatalog {
    pub generated_at: DateTime<Utc>,
    #[serde(default)]
    pub models: BTreeMap<String, RateCard>,
}

#[derive(Debug, Error)]
pub enum CatalogParseError {
    #[error("invalid catalog JSON: {0}")]
    InvalidJson(String),
    #[error("invalid catalog structure: {0}")]
    InvalidStructure(String),
    #[error("catalog yielded zero valid rate cards")]
    EmptyCatalog,
}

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

#[derive(Copy, Clone, Eq, PartialEq)]
enum Vendor {
    Anthropic,
    OpenAi,
    Google,
    XAi,
    Other,
}

fn detect_vendor(provider: Option<&str>, model_id: &str) -> Vendor {
    let prov = provider.unwrap_or_default().to_ascii_lowercase();
    let model = model_id.to_ascii_lowercase();

    if prov.contains("anthropic") || prov.contains("claude") || model.contains("claude") {
        Vendor::Anthropic
    } else if prov.contains("google")
        || prov.contains("gemini")
        || prov.contains("vertex")
        || model.contains("gemini")
    {
        Vendor::Google
    } else if prov.contains("xai") || prov.contains("x-ai") || model.contains("grok") {
        Vendor::XAi
    } else if prov.contains("openai")
        || prov.contains("azure")
        || model.starts_with("gpt-")
        || model.starts_with("openai/")
        || model.starts_with("o1")
        || model.starts_with("o3")
        || model.starts_with("o4")
        || model.starts_with("codex")
        || model.starts_with("chatgpt")
    {
        Vendor::OpenAi
    } else {
        Vendor::Other
    }
}

fn tier_mode_for_vendor(vendor: Vendor) -> TierMode {
    match vendor {
        Vendor::Anthropic | Vendor::Google | Vendor::XAi => TierMode::WholeRequest,
        Vendor::OpenAi | Vendor::Other => TierMode::Marginal,
    }
}

fn fill_rates(
    input: u64,
    output: u64,
    thinking: Option<u64>,
    cache_read: Option<u64>,
    cache_write_5m: Option<u64>,
    cache_write_1h: Option<u64>,
    vendor: Vendor,
) -> ModelRates {
    let resolved_thinking = thinking.unwrap_or(output);
    let resolved_cache_read = cache_read.unwrap_or(input / 10);
    let resolved_cache_write_5m = cache_write_5m.unwrap_or_else(|| match vendor {
        Vendor::OpenAi | Vendor::Google => input,
        Vendor::Anthropic | Vendor::XAi | Vendor::Other => input.saturating_mul(5) / 4,
    });
    let resolved_cache_write_1h = cache_write_1h.unwrap_or_else(|| match vendor {
        Vendor::OpenAi | Vendor::Google => input,
        Vendor::Anthropic | Vendor::XAi | Vendor::Other => input.saturating_mul(2),
    });
    ModelRates {
        input_micro_per_mtok: input,
        output_micro_per_mtok: output,
        thinking_micro_per_mtok: resolved_thinking,
        cache_read_micro_per_mtok: resolved_cache_read,
        cache_write_5m_micro_per_mtok: resolved_cache_write_5m,
        cache_write_1h_micro_per_mtok: resolved_cache_write_1h,
    }
}

fn parse_decimal_to_scaled_u64(raw: &str, scale_exp: i32) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') {
        return None;
    }
    let unsigned = trimmed.strip_prefix('+').unwrap_or(trimmed);

    let (mantissa, exp_part) = match unsigned.find(['e', 'E']) {
        Some(idx) => {
            let exp_str = &unsigned[idx + 1..];
            let exp_val: i32 = exp_str.parse().ok()?;
            (&unsigned[..idx], exp_val)
        }
        None => (unsigned, 0i32),
    };

    let (int_part, frac_part) = match mantissa.split_once('.') {
        Some((i, f)) => {
            if f.contains('.') {
                return None;
            }
            (i, f)
        }
        None => (mantissa, ""),
    };

    if int_part.is_empty() && frac_part.is_empty() {
        return None;
    }
    if !int_part.bytes().all(|b| b.is_ascii_digit())
        || !frac_part.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }

    let frac_len = i32::try_from(frac_part.len()).ok()?;
    let mut total_exp = scale_exp.checked_add(exp_part)?.checked_sub(frac_len)?;

    let mut digits: Vec<u8> = Vec::with_capacity(int_part.len() + frac_part.len());
    for b in int_part.bytes().chain(frac_part.bytes()) {
        let d = b - b'0';
        if !digits.is_empty() || d != 0 {
            digits.push(d);
        }
    }
    while digits.last() == Some(&0) {
        digits.pop();
        total_exp = total_exp.checked_add(1)?;
    }

    if digits.is_empty() {
        return Some(0);
    }

    if total_exp >= 0 {
        let mut value: u128 = 0;
        for &d in &digits {
            value = value.checked_mul(10)?.checked_add(u128::from(d))?;
        }
        let exp_u32 = u32::try_from(total_exp).ok()?;
        let factor = 10u128.checked_pow(exp_u32)?;
        let scaled = value.checked_mul(factor)?;
        u64::try_from(scaled).ok()
    } else {
        let shift = usize::try_from(total_exp.checked_neg()?).ok()?;
        if shift > digits.len() {
            return Some(0);
        }
        let keep = digits.len() - shift;
        let mut whole: u128 = 0;
        for &d in &digits[..keep] {
            whole = whole.checked_mul(10)?.checked_add(u128::from(d))?;
        }
        if digits[keep] >= 5 {
            whole = whole.checked_add(1)?;
        }
        u64::try_from(whole).ok()
    }
}

fn parse_json_rate(val: Option<&Value>, scale_exp: i32) -> Option<u64> {
    let raw = match val? {
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        _ => return None,
    };
    parse_decimal_to_scaled_u64(&raw, scale_exp)
}

pub fn bundled_price_catalog() -> PriceCatalog {
    serde_json::from_str(BUNDLED_CATALOG_JSON).unwrap_or_default()
}

pub fn default_price_table() -> BTreeMap<String, ModelRates> {
    bundled_price_catalog()
        .models
        .into_iter()
        .map(|(k, v)| (k, v.base))
        .collect()
}

pub fn parse_litellm_catalog(
    json: &str,
    generated_at: DateTime<Utc>,
) -> Result<PriceCatalog, CatalogParseError> {
    let root: Value =
        serde_json::from_str(json).map_err(|e| CatalogParseError::InvalidJson(e.to_string()))?;
    let Some(map) = root.as_object() else {
        return Err(CatalogParseError::InvalidStructure(
            "expected JSON object at root of LiteLLM catalog".to_owned(),
        ));
    };

    let mut models = BTreeMap::new();
    for (model_id, entry) in map {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let Some(input) = parse_json_rate(obj.get("input_cost_per_token"), 12) else {
            continue;
        };
        let Some(output) = parse_json_rate(obj.get("output_cost_per_token"), 12) else {
            continue;
        };

        let provider = obj.get("litellm_provider").and_then(Value::as_str);
        let vendor = detect_vendor(provider, model_id);

        let thinking = parse_json_rate(obj.get("output_cost_per_reasoning_token"), 12);
        let cache_read = parse_json_rate(obj.get("cache_read_input_token_cost"), 12);
        let cache_write_5m = parse_json_rate(obj.get("cache_creation_input_token_cost"), 12);
        let cache_write_1h =
            parse_json_rate(obj.get("cache_creation_input_token_cost_above_1hr"), 12);

        let base = fill_rates(
            input,
            output,
            thinking,
            cache_read,
            cache_write_5m,
            cache_write_1h,
            vendor,
        );

        let hi_in_opt = parse_json_rate(obj.get("input_cost_per_token_above_200k_tokens"), 12);
        let hi_out_opt = parse_json_rate(obj.get("output_cost_per_token_above_200k_tokens"), 12);
        let above_200k = if hi_in_opt.is_some() || hi_out_opt.is_some() {
            let hi_in = hi_in_opt.unwrap_or(input);
            let hi_out = hi_out_opt.unwrap_or(output);
            let hi_think = parse_json_rate(
                obj.get("output_cost_per_reasoning_token_above_200k_tokens"),
                12,
            );
            let hi_cr =
                parse_json_rate(obj.get("cache_read_input_token_cost_above_200k_tokens"), 12);
            let hi_cw5 = parse_json_rate(
                obj.get("cache_creation_input_token_cost_above_200k_tokens"),
                12,
            );
            let hi_cw1 = parse_json_rate(
                obj.get("cache_creation_input_token_cost_above_1hr_above_200k_tokens"),
                12,
            );
            Some(fill_rates(
                hi_in, hi_out, hi_think, hi_cr, hi_cw5, hi_cw1, vendor,
            ))
        } else {
            None
        };

        models.insert(
            model_id.clone(),
            RateCard {
                base,
                above_200k,
                tier_mode: tier_mode_for_vendor(vendor),
            },
        );
    }

    if models.is_empty() {
        return Err(CatalogParseError::EmptyCatalog);
    }

    Ok(PriceCatalog {
        generated_at,
        models,
    })
}

pub fn parse_models_dev_catalog(
    json: &str,
    generated_at: DateTime<Utc>,
) -> Result<PriceCatalog, CatalogParseError> {
    let root: Value =
        serde_json::from_str(json).map_err(|e| CatalogParseError::InvalidJson(e.to_string()))?;
    let Some(providers) = root.as_object() else {
        return Err(CatalogParseError::InvalidStructure(
            "expected JSON object at root of models.dev catalog".to_owned(),
        ));
    };

    let mut models = BTreeMap::new();
    for (provider_id, provider_val) in providers {
        let Some(model_map) = provider_val.get("models").and_then(Value::as_object) else {
            continue;
        };
        for (model_id, model_val) in model_map {
            let Some(cost) = model_val.get("cost").and_then(Value::as_object) else {
                continue;
            };
            let Some(input) = parse_json_rate(cost.get("input"), 6) else {
                continue;
            };
            let Some(output) = parse_json_rate(cost.get("output"), 6) else {
                continue;
            };

            let vendor = detect_vendor(Some(provider_id), model_id);
            let thinking = parse_json_rate(cost.get("reasoning"), 6);
            let cache_read = parse_json_rate(cost.get("cache_read"), 6);
            let cache_write_5m = parse_json_rate(cost.get("cache_write"), 6);
            let cache_write_1h = parse_json_rate(cost.get("cache_write_1h"), 6);

            let base = fill_rates(
                input,
                output,
                thinking,
                cache_read,
                cache_write_5m,
                cache_write_1h,
                vendor,
            );

            let above_200k = cost
                .get("context_over_200k")
                .and_then(Value::as_object)
                .and_then(|hi| {
                    let hi_in = parse_json_rate(hi.get("input"), 6);
                    let hi_out = parse_json_rate(hi.get("output"), 6);
                    if hi_in.is_none() && hi_out.is_none() {
                        return None;
                    }
                    Some(fill_rates(
                        hi_in.unwrap_or(input),
                        hi_out.unwrap_or(output),
                        parse_json_rate(hi.get("reasoning"), 6),
                        parse_json_rate(hi.get("cache_read"), 6),
                        parse_json_rate(hi.get("cache_write"), 6),
                        parse_json_rate(hi.get("cache_write_1h"), 6),
                        vendor,
                    ))
                });

            let card = RateCard {
                base,
                above_200k,
                tier_mode: tier_mode_for_vendor(vendor),
            };
            models.entry(model_id.clone()).or_insert(card);
        }
    }

    if models.is_empty() {
        return Err(CatalogParseError::EmptyCatalog);
    }

    Ok(PriceCatalog {
        generated_at,
        models,
    })
}

pub fn merge_source_catalogs(
    litellm: Option<&PriceCatalog>,
    models_dev: Option<&PriceCatalog>,
) -> PriceCatalog {
    let mut models = BTreeMap::new();
    let mut generated_at = DateTime::UNIX_EPOCH;

    if let Some(mdev) = models_dev {
        generated_at = generated_at.max(mdev.generated_at);
        for (k, v) in &mdev.models {
            models.insert(k.clone(), *v);
        }
    }
    if let Some(l) = litellm {
        generated_at = generated_at.max(l.generated_at);
        for (k, v) in &l.models {
            models.insert(k.clone(), *v);
        }
    }

    PriceCatalog {
        generated_at,
        models,
    }
}

pub fn select_active_catalog(
    bundled: &PriceCatalog,
    cached: Option<&PriceCatalog>,
) -> PriceCatalog {
    let Some(cached) = cached else {
        return bundled.clone();
    };
    let (older, newer) = if cached.generated_at >= bundled.generated_at {
        (bundled, cached)
    } else {
        (cached, bundled)
    };
    let mut models = older.models.clone();
    for (k, v) in &newer.models {
        models.insert(k.clone(), *v);
    }
    PriceCatalog {
        generated_at: newer.generated_at,
        models,
    }
}

fn strip_known_provider_prefix(s: &str) -> &str {
    if let Some(rest) = s.strip_prefix("openrouter/") {
        if let Some((_, after_provider)) = rest.split_once('/') {
            return after_provider;
        }
        return rest;
    }
    for prefix in [
        "anthropic/",
        "openai/",
        "google/",
        "gemini/",
        "vertex_ai/",
        "bedrock/",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            return rest;
        }
    }
    s
}

fn has_known_provider_prefix(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    strip_known_provider_prefix(&lower) != lower
}

fn strip_trailing_date(s: &str) -> &str {
    if s.len() > 9 {
        let split_at = s.len() - 9;
        let bytes = s.as_bytes();
        if bytes[split_at] == b'-' && bytes[split_at + 1..].iter().all(u8::is_ascii_digit) {
            return &s[..split_at];
        }
    }
    s
}

fn strip_effort_suffix(s: &str) -> Option<&str> {
    for suffix in ["-latest", "-medium", "-high", "-low", "-h", "-l", "-m"] {
        if let Some(stripped) = s.strip_suffix(suffix) {
            if !stripped.is_empty() {
                return Some(stripped);
            }
        }
    }
    None
}

fn normalize_structural_base(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    let without_prefix = strip_known_provider_prefix(&lower);
    let punct_normalized: String = without_prefix
        .chars()
        .map(|c| if c == '.' || c == '@' { '-' } else { c })
        .collect();
    strip_trailing_date(&punct_normalized).to_owned()
}

fn lookup_normalized<'a>(target: &str, catalog: &'a PriceCatalog) -> Option<&'a RateCard> {
    if let Some(card) = catalog.models.get(target) {
        return Some(card);
    }
    for (k, v) in &catalog.models {
        if !has_known_provider_prefix(k) && normalize_structural_base(k) == target {
            return Some(v);
        }
    }
    None
}

pub fn lookup_rate_card<'a>(model: &str, catalog: &'a PriceCatalog) -> Option<&'a RateCard> {
    if let Some(card) = catalog.models.get(model) {
        return Some(card);
    }

    let structural = normalize_structural_base(model);
    if let Some(card) = lookup_normalized(&structural, catalog) {
        return Some(card);
    }

    if let Some(without_effort) = strip_effort_suffix(&structural) {
        let stripped = strip_trailing_date(without_effort);
        if let Some(card) = lookup_normalized(stripped, catalog) {
            return Some(card);
        }
    }

    None
}

pub fn lookup_rates(model: &str, _config: &PricingConfig) -> Option<ModelRates> {
    let catalog = bundled_price_catalog();
    lookup_rate_card(model, &catalog).map(|c| c.base)
}

fn rates_picodollars(tokens: &TokenCounts, rates: &ModelRates) -> u128 {
    u128::from(tokens.input_tokens)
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
        )
}

fn event_picodollars(tokens: &TokenCounts, card: &RateCard) -> u128 {
    let Some(high) = card.above_200k else {
        return rates_picodollars(tokens, &card.base);
    };
    match card.tier_mode {
        TierMode::WholeRequest => {
            let prompt_tokens = tokens
                .input_tokens
                .saturating_add(tokens.cache_read_tokens)
                .saturating_add(tokens.cache_write_5m_tokens)
                .saturating_add(tokens.cache_write_1h_tokens);
            if prompt_tokens > LONG_CONTEXT_THRESHOLD_TOKENS {
                rates_picodollars(tokens, &high)
            } else {
                rates_picodollars(tokens, &card.base)
            }
        }
        TierMode::Marginal => {
            let split = |n: u64, base_r: u64, high_r: u64| -> u128 {
                let lo = n.min(LONG_CONTEXT_THRESHOLD_TOKENS);
                let hi = n.saturating_sub(LONG_CONTEXT_THRESHOLD_TOKENS);
                u128::from(lo)
                    .saturating_mul(u128::from(base_r))
                    .saturating_add(u128::from(hi).saturating_mul(u128::from(high_r)))
            };
            split(
                tokens.input_tokens,
                card.base.input_micro_per_mtok,
                high.input_micro_per_mtok,
            )
            .saturating_add(split(
                tokens.output_tokens,
                card.base.output_micro_per_mtok,
                high.output_micro_per_mtok,
            ))
            .saturating_add(split(
                tokens.thinking_tokens,
                card.base.thinking_micro_per_mtok,
                high.thinking_micro_per_mtok,
            ))
            .saturating_add(split(
                tokens.cache_read_tokens,
                card.base.cache_read_micro_per_mtok,
                high.cache_read_micro_per_mtok,
            ))
            .saturating_add(split(
                tokens.cache_write_5m_tokens,
                card.base.cache_write_5m_micro_per_mtok,
                high.cache_write_5m_micro_per_mtok,
            ))
            .saturating_add(split(
                tokens.cache_write_1h_tokens,
                card.base.cache_write_1h_micro_per_mtok,
                high.cache_write_1h_micro_per_mtok,
            ))
        }
    }
}

fn round_picodollars_to_nanodollars(picodollars: u128) -> u64 {
    let rounded = picodollars.saturating_add(500) / 1_000;
    u64::try_from(rounded).unwrap_or(u64::MAX)
}

pub fn price_tokens(tokens: &TokenCounts, rates: &ModelRates) -> u64 {
    round_picodollars_to_nanodollars(rates_picodollars(tokens, rates))
}

pub fn compute_roi_bps(api_cost_nanodollars: u64, plan_price_nanodollars: u64) -> Option<u64> {
    if plan_price_nanodollars == 0 {
        return None;
    }
    let numerator = u128::from(api_cost_nanodollars).saturating_mul(10_000);
    let bps = numerator / u128::from(plan_price_nanodollars);
    Some(u64::try_from(bps).unwrap_or(u64::MAX))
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

pub fn format_usd_from_nanodollars(nanodollars: u64) -> String {
    let total_cents = u128::from(nanodollars).saturating_add(5_000_000) / 10_000_000;
    let dollars = total_cents / 100;
    let cents = total_cents % 100;
    format!("${dollars}.{cents:02}")
}
