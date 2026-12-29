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
    } else if model.starts_with("glm-") {
        Some("zai")
    } else if model.starts_with("deepseek-") {
        Some("deepseek")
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
        let id = self.aliases.get(model).map_or(model, String::as_str);
        if self.overrides.contains(id) {
            return self.catalog.models.get(id);
        }
        lookup_rate_card(id, &self.catalog)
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

struct Ambiguous;
type Selection<'a> = Result<Option<(&'a String, &'a RateCard)>, Ambiguous>;

fn selected<'a>(model: &str, prefix: &str, catalog: &'a PriceCatalog) -> Selection<'a> {
    let models = &catalog.models;
    if let Some(pair) = models.get_key_value(&format!("{prefix}{model}")) {
        return Ok(Some(pair));
    }
    let structural = normalize_structural_base(model);
    let candidates = [
        Some(structural.as_str()),
        strip_effort_suffix(&structural).map(strip_trailing_date),
    ];
    for target in candidates.into_iter().flatten() {
        if let Some(pair) = models.get_key_value(&format!("{prefix}{target}")) {
            return Ok(Some(pair));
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
            if matches.any(|(_, v)| v != first.1) {
                return Err(Ambiguous);
            }
            return Ok(Some(first));
        }
    }
    Ok(None)
}

// Some clients encode a decimal version as 5p3. Restrict this to the
// version component, so arbitrary letters in model names remain significant.
fn publisher_card<'a>(model: &str, provider: &str, catalog: &'a PriceCatalog) -> Selection<'a> {
    let prefix = format!("@{provider}/");
    if let Some(pair) = selected(model, &prefix, catalog)? {
        return Ok(Some(pair));
    }
    let lower = model.to_ascii_lowercase();
    let Some((family, rest)) = lower.split_once('-') else {
        return Ok(None);
    };
    let version = rest.split('-').next().unwrap_or_default();
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let normalized = if matches!(family, "deepseek" | "glm")
        && let Some((major, minor)) = version.strip_prefix('v').unwrap_or(version).split_once('p')
        && digits(major)
        && digits(minor)
    {
        let dotted = lower.replacen(version, &version.replace('p', "."), 1);
        if let Some(pair) = selected(&dotted, &prefix, catalog)? {
            return Ok(Some(pair));
        }
        dotted
    } else {
        lower
    };
    // DeepSeek publishes dated V4.1 Flash builds under one API ID.
    // https://api-docs.deepseek.com/updates/
    if provider == "deepseek"
        && let Some(date) = normalized.strip_prefix("deepseek-v4.1-flash-")
        && date.len() == 4
        && digits(date)
    {
        if let Some(pair) = selected("deepseek-v4.1-flash", &prefix, catalog)? {
            return Ok(Some(pair));
        }
        return selected("deepseek-flash", &prefix, catalog);
    }
    Ok(None)
}

fn resolve<'a>(
    model: &str,
    provider: Option<&str>,
    catalog: &'a PriceCatalog,
) -> Option<(&'a String, &'a RateCard)> {
    if let Some(provider) = provider.filter(|p| !p.is_empty()) {
        let provider = canonical(provider);
        if let Some(pair) = publisher_card(model, provider, catalog).ok()? {
            return Some(pair);
        }
        // The desktop client records its gateway as the provider. Never
        // substitute publisher rates for an arbitrary named reseller.
        if provider == "neon_desktop"
            && let Some(owner) = publisher(&model.to_ascii_lowercase())
            && let Some(pair) = publisher_card(model, owner, catalog).ok()?
        {
            return Some(pair);
        }
        // Hand-configured and older catalogs can contain only the bare model ID.
        let bare = selected(model, "", catalog).ok()??;
        if catalog
            .models
            .keys()
            .any(|k| k.starts_with('@') && k.split_once('/').is_some_and(|(_, id)| id == bare.0))
        {
            return None;
        }
        return Some(bare);
    }
    if let Some(owner) = publisher(&model.to_ascii_lowercase())
        && let Some(pair) = publisher_card(model, owner, catalog).ok()?
    {
        return Some(pair);
    }
    selected(model, "", catalog).ok().flatten()
}

pub fn lookup_rate_card<'a>(model: &str, catalog: &'a PriceCatalog) -> Option<&'a RateCard> {
    resolve(model, None, catalog).map(|(_, card)| card)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Covers: R-PR-7 R-PR-8 R-PR-11
    #[test]
    fn desktop_and_release_spellings_reuse_publisher_history() {
        let mut catalog = PriceCatalog::default();
        let card = RateCard::default();
        let mut history = PriceHistory::new();
        for (model, provider, key) in [
            ("gpt-6.2-sol", Some("neon_desktop"), "@openai/gpt-6.2-sol"),
            (
                "gemini-4-neon",
                Some("neon_desktop"),
                "@google/gemini-4-neon",
            ),
            ("glm-5p3-flash", None, "@zai/glm-5.3-flash"),
            ("deepseek-v4p1-flash-1017", None, "@deepseek/deepseek-flash"),
            ("deepseek-v4p1-flash-1214", None, "@deepseek/deepseek-flash"),
        ] {
            catalog.models.insert(key.into(), card);
            history.insert(
                key.into(),
                vec![Observation {
                    observed_at_us: 42,
                    source: "models.dev".into(),
                    card,
                }],
            );
            assert_eq!(
                resolve(model, provider, &catalog).map(|p| p.0.as_str()),
                Some(key)
            );
            assert_eq!(resolve(model, Some("unrelated"), &catalog), None);
        }
        let prices = ConfiguredPrices {
            catalog,
            aliases: BTreeMap::new(),
            overrides: BTreeSet::new(),
            history: Arc::new(history),
        };
        assert_eq!(
            prices.observations("glm-5p3-flash", None)[0].observed_at_us,
            42
        );
        assert!(
            prices
                .observations("deepseek-v5p2-flash-0101", None)
                .is_empty()
        );
        let mut catalog = prices.catalog;
        catalog
            .models
            .insert("@neon_desktop/gpt-6.2-sol".into(), card);
        assert_eq!(
            resolve("gpt-6.2-sol", Some("neon_desktop"), &catalog).map(|p| p.0.as_str()),
            Some("@neon_desktop/gpt-6.2-sol")
        );
    }

    // Covers: R-PR-7 R-PR-8 R-MAN-4
    #[test]
    fn preserve_exact_rates_and_reject_unrelated_suffixes() {
        let mut catalog = PriceCatalog::default();
        let publisher = RateCard::default();
        let mut custom = publisher;
        custom.base.input_micro_per_mtok = 99;
        catalog
            .models
            .insert("@deepseek/deepseek-flash".into(), publisher);
        catalog.models.insert("@zai/glm-5.3".into(), publisher);
        catalog.models.insert("glm-5p3".into(), custom);
        let prices = ConfiguredPrices {
            catalog,
            aliases: BTreeMap::from([("alias".into(), "glm-5p3".into())]),
            overrides: BTreeSet::from(["glm-5p3".into()]),
            history: Arc::default(),
        };
        assert_eq!(prices.rate("alias"), Some(&custom));
        assert_eq!(prices.rate("glm-5.3"), Some(&publisher));
        assert_eq!(prices.observations("alias", None)[0].source, "override");
        for model in [
            "deepseek-v4p1-flash-abc1",
            "deepseek-v4p1-flash-101",
            "deepseek-v4p1-flash-10171",
            "glm-5p3-preview",
        ] {
            assert_eq!(prices.rate(model), None);
        }
        let mut catalog = prices.catalog;
        catalog
            .models
            .insert("@deepseek/deepseek-v4.1-flash-1017".into(), custom);
        assert_eq!(catalog.rate("deepseek-v4p1-flash-1017"), Some(&custom));
    }
}
