use std::collections::BTreeMap;

use jiff::Timestamp;
use serde_json::Value;

use super::catalog::{CatalogParseError, PriceCatalog};
use super::rates::{ModelRates, RateCard, TierMode};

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
) -> ModelRates {
    let resolved_thinking = thinking.unwrap_or(output);
    let resolved_cache_read = cache_read.unwrap_or(super::rates::MISSING);
    let resolved_cache_write_5m = cache_write_5m.unwrap_or(super::rates::MISSING);
    let resolved_cache_write_1h = cache_write_1h.unwrap_or(super::rates::MISSING);
    ModelRates {
        input_micro_per_mtok: input,
        output_micro_per_mtok: output,
        thinking_micro_per_mtok: resolved_thinking,
        cache_read_micro_per_mtok: resolved_cache_read,
        cache_write_5m_micro_per_mtok: resolved_cache_write_5m,
        cache_write_1h_micro_per_mtok: resolved_cache_write_1h,
    }
}

pub fn parse_decimal_to_scaled_u64(raw: &str, scale_exp: i32) -> Option<u64> {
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

pub fn parse_litellm_catalog(
    json: &str,
    generated_at: Timestamp,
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
            Some(fill_rates(hi_in, hi_out, hi_think, hi_cr, hi_cw5, hi_cw1))
        } else {
            None
        };

        let card = RateCard {
            base,
            above_200k,
            tier_mode: tier_mode_for_vendor(vendor),
        };
        models.insert(model_id.clone(), card);
        if let Some(provider) = provider.or_else(|| super::lookup::publisher(model_id)) {
            let provider = super::lookup::canonical(provider);
            let id = model_id
                .strip_prefix("gemini/")
                .filter(|_| provider == "google")
                .or_else(|| model_id.strip_prefix(&format!("{provider}/")))
                .unwrap_or(model_id);
            models.insert(format!("@{provider}/{id}"), card);
            if super::lookup::publisher(id) == Some(provider) {
                models.entry(id.to_owned()).or_insert(card);
            }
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

pub fn parse_models_dev_catalog(
    json: &str,
    generated_at: Timestamp,
) -> Result<PriceCatalog, CatalogParseError> {
    let root: Value =
        serde_json::from_str(json).map_err(|e| CatalogParseError::InvalidJson(e.to_string()))?;
    let Some(providers) = root.as_object() else {
        return Err(CatalogParseError::InvalidStructure(
            "expected JSON object at root of models.dev catalog".to_owned(),
        ));
    };

    let mut models = BTreeMap::new();
    let mut defaults = BTreeMap::<String, Option<RateCard>>::new();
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
                    ))
                });

            let card = RateCard {
                base,
                above_200k,
                tier_mode: tier_mode_for_vendor(vendor),
            };
            let provider = super::lookup::canonical(provider_id);
            models.insert(format!("@{provider}/{model_id}"), card);
            if super::lookup::publisher(model_id) == Some(provider) {
                models.insert(model_id.clone(), card);
            }
            let prior = defaults.entry(model_id.clone()).or_insert(Some(card));
            if *prior != Some(card) {
                *prior = None;
            }
        }
    }

    for (model, card) in defaults {
        if let Some(card) = card {
            models.entry(model).or_insert(card);
        }
    }
    // Keep the secondary cards alongside resolved prices for source attribution.
    models.extend(
        models
            .iter()
            .map(|(k, v)| (format!("models.dev:{k}"), *v))
            .collect::<Vec<_>>(),
    );
    if models.is_empty() {
        return Err(CatalogParseError::EmptyCatalog);
    }

    Ok(PriceCatalog {
        generated_at,
        models,
    })
}
