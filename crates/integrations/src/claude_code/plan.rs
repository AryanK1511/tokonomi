use crate::config::plan_label;
use serde_json::Value;
use std::path::Path;

pub(crate) fn detect(home: &Path) -> Option<&'static str> {
    let text = std::fs::read_to_string(home.join(".claude.json")).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let account = value.get("oauthAccount")?;
    let tier = plan_label(account.get("organizationRateLimitTier"));
    let tier_is = |t: &str| tier == t || tier.ends_with(&format!("_{t}"));
    match plan_label(account.get("organizationType")).as_str() {
        "claude_pro" => Some("pro"),
        "claude_max" if tier_is("max_5x") => Some("max"),
        "claude_max" if tier_is("max_20x") => Some("ultra"),
        _ => None,
    }
}
