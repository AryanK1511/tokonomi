use crate::registry::{Registry, builtin};
use crate::tools::TOOLS;
pub use tokonomi_core::config::*;
use tokonomi_core::model::Tool;

pub fn parse_tokonomi_config(input: &str) -> Result<TokonomiConfig, ConfigError> {
    Registry::builtin().parse_config(input, &[])
}

pub fn default_capture() -> CapturePolicy {
    CapturePolicy {
        tools: Registry::builtin().tools(),
        ..CapturePolicy::default()
    }
}

pub(crate) fn plan_label(value: Option<&serde_json::Value>) -> String {
    value
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_lowercase()
}

pub fn initial_subscriptions(
    home: &std::path::Path,
) -> impl Iterator<Item = (&'static str, &'static str)> + '_ {
    TOOLS.iter().filter_map(move |tool| {
        let source = tool.subscription.as_ref()?;
        Some((source.provider, source.detect?(home)?))
    })
}

pub fn provider_for_tool(tool: Tool) -> &'static str {
    builtin(tool)
        .and_then(|m| m.subscription.as_ref().map(|s| s.provider))
        .unwrap_or_default()
}

pub fn resolve_plan_prices(subscriptions: &[Subscription]) -> PlanPrices {
    let mut prices = PlanPrices::default();
    for sub in subscriptions {
        let price = sub.price();
        prices.overall_nanodollars = prices.overall_nanodollars.saturating_add(price);
        for m in TOOLS.iter().filter(|m| {
            m.subscription
                .as_ref()
                .is_some_and(|s| s.provider == sub.provider)
        }) {
            let slot = prices.by_tool.entry(m.id).or_default();
            *slot = slot.saturating_add(price);
        }
    }
    prices
}

pub fn parse_at(path: &std::path::Path, text: &str) -> Result<TokonomiConfig, ConfigError> {
    let registry = Registry::discover(path.parent().unwrap_or_else(|| std::path::Path::new(".")));
    let document: serde_json::Value = serde_json::from_str(text)?;
    let db_path = document
        .get("db_path")
        .and_then(|v| v.as_str())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .map(|h| std::path::PathBuf::from(h).join(".local/share/tokonomi/tokonomi.sqlite"))
        });
    let known = db_path
        .as_deref()
        .and_then(|p| tokonomi_store::peek_known_tools(p).ok())
        .unwrap_or_default();
    registry.parse_with_history(text, &known)
}
