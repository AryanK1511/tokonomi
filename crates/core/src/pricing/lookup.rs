use super::{PriceCatalog, RateCard};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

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
        if let Some(stripped) = s.strip_suffix(suffix)
            && !stripped.is_empty()
        {
            return Some(stripped);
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

pub(super) fn canonical(provider: &str) -> &str {
    match provider {
        "gemini" => "google",
        "x-ai" => "xai",
        other => other,
    }
}

pub(super) fn publisher(model: &str) -> Option<&'static str> {
    if model.starts_with("claude-") {
        Some("anthropic")
    } else if model.starts_with("gemini-") {
        Some("google")
    } else if model.starts_with("grok-") {
        Some("xai")
    } else if ["o1", "o3", "o4", "gpt-", "codex", "chatgpt"]
        .iter()
        .any(|s| model.starts_with(s))
    {
        Some("openai")
    } else {
        None
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Observation {
    pub observed_at_us: i64,
    pub source: String,
    pub card: RateCard,
}
pub type PriceHistory = BTreeMap<String, Vec<Observation>>;

impl PriceCatalog {
    pub fn observation(&self, k: &str, card: &RateCard) -> Observation {
        let source = if let Some(primary) = self.models.get(&format!("litellm:{k}")) {
            if primary == card {
                "litellm"
            } else {
                "litellm + models.dev"
            }
        } else if self.models.contains_key(&format!("models.dev:{k}")) {
            "models.dev"
        } else {
            "litellm"
        };
        Observation {
            observed_at_us: self.generated_at.as_microsecond(),
            source: source.into(),
            card: *card,
        }
    }
}

pub trait RateLookup {
    fn rate(&self, model: &str) -> Option<&RateCard>;
    fn checked_at(&self) -> i64 {
        0
    }
    fn observations(&self, model: &str, _provider: Option<&str>) -> Vec<Observation> {
        self.rate(model)
            .map(|card| Observation {
                card: *card,
                observed_at_us: self.checked_at(),
                source: "override".into(),
            })
            .into_iter()
            .collect()
    }
}

impl RateLookup for PriceCatalog {
    fn rate(&self, model: &str) -> Option<&RateCard> {
        lookup_rate_card(model, self)
    }
    fn checked_at(&self) -> i64 {
        self.generated_at.as_microsecond()
    }
    fn observations(&self, model: &str, provider: Option<&str>) -> Vec<Observation> {
        resolve(model, provider, self)
            .map(|(id, card)| self.observation(id, card))
            .into_iter()
            .collect()
    }
}

#[derive(Debug)]
pub struct ConfiguredPrices {
    pub(crate) catalog: PriceCatalog,
    pub(crate) aliases: BTreeMap<String, String>,
    pub(crate) overrides: BTreeSet<String>,
    pub(crate) history: Arc<PriceHistory>,
}
impl ConfiguredPrices {
    pub fn with_history(mut self, history: Arc<PriceHistory>) -> Self {
        // A temporary outage or delisting must not hide previously observed rates.
        for (id, series) in history.iter() {
            if let Some(last) = series.last()
                && !self.catalog.models.contains_key(id)
            {
                self.catalog.models.insert(id.clone(), last.card);
            }
        }
        self.history = history;
        self
    }
}
impl RateLookup for ConfiguredPrices {
    fn rate(&self, model: &str) -> Option<&RateCard> {
        lookup_rate_card(
            self.aliases.get(model).map_or(model, String::as_str),
            &self.catalog,
        )
    }
    fn checked_at(&self) -> i64 {
        self.catalog.checked_at()
    }
    fn observations(&self, model: &str, provider: Option<&str>) -> Vec<Observation> {
        let id = self.aliases.get(model).map_or(model, String::as_str);
        if self.overrides.contains(id) {
            return vec![Observation {
                observed_at_us: self.checked_at(),
                card: self.catalog.models[id],
                source: "override".into(),
            }];
        }
        let Some((key, card)) = resolve(id, provider, &self.catalog) else {
            return Vec::new();
        };
        self.history
            .get(key)
            .cloned()
            .unwrap_or_else(|| vec![self.catalog.observation(key, card)])
    }
}

fn selected<'a>(
    model: &str,
    prefix: &str,
    catalog: &'a PriceCatalog,
) -> Option<(&'a String, &'a RateCard)> {
    let models = &catalog.models;
    if let Some(pair) = models.get_key_value(&format!("{prefix}{model}")) {
        return Some(pair);
    }
    let structural = normalize_structural_base(model);
    let candidates = [
        Some(structural.as_str()),
        strip_effort_suffix(&structural).map(strip_trailing_date),
    ];
    for target in candidates.into_iter().flatten() {
        if let Some(pair) = models.get_key_value(&format!("{prefix}{target}")) {
            return Some(pair);
        }
        let mut matches = models
            .range(prefix.to_owned()..)
            .take_while(|(k, _)| k.starts_with(prefix))
            .filter(|(key, _)| {
                let id = &key[prefix.len()..];
                !id.starts_with('@')
                    && !id.contains(':')
                    && !has_known_provider_prefix(id)
                    && normalize_structural_base(id) == target
            });
        if let Some(first) = matches.next() {
            return matches.all(|(_, v)| v == first.1).then_some(first);
        }
    }
    None
}

fn resolve<'a>(
    model: &str,
    provider: Option<&str>,
    catalog: &'a PriceCatalog,
) -> Option<(&'a String, &'a RateCard)> {
    if let Some(provider) = provider.filter(|p| !p.is_empty()) {
        let provider = canonical(provider);
        if let Some(pair) = selected(model, &format!("@{provider}/"), catalog) {
            return Some(pair);
        }
        // Hand-configured and older catalogs can contain only the bare model ID.
        let bare = selected(model, "", catalog)?;
        if catalog
            .models
            .keys()
            .any(|k| k.starts_with('@') && k.split_once('/').is_some_and(|(_, id)| id == bare.0))
        {
            return None;
        }
        return Some(bare);
    }
    selected(model, "", catalog)
}

pub fn lookup_rate_card<'a>(model: &str, catalog: &'a PriceCatalog) -> Option<&'a RateCard> {
    selected(model, "", catalog).map(|(_, card)| card)
}
