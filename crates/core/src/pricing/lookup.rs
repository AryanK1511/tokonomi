use super::catalog::{PriceCatalog, bundled_price_catalog};
use super::rates::{ModelRates, RateCard};
use super::report::PricingConfig;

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
