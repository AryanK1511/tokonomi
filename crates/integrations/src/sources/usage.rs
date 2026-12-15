use jiff::Timestamp;
use serde::Deserialize;
use serde_json::Value;
use tokonomi_core::model::{
    BillingMethod, TokenCounts, Tool, UsageEvent, compute_event_id, normalize_event,
};

pub(crate) fn portable_identifier(value: &str) -> bool {
    !value.trim().is_empty()
        && !value.trim_start().starts_with(['/', '~'])
        && !value.contains('\\')
        && !value.contains(":/")
        && !value.contains(char::is_control)
        && !value.split('/').any(|part| part == ".." || part == ".")
        && !tokonomi_core::redact::contains_secret(value)
}

pub(crate) fn text(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| !s.trim().is_empty())
}

pub(crate) fn portable_provider(value: &str) -> bool {
    !value.contains('@') && portable_identifier(value)
}

pub(crate) fn provider_id(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|s| portable_provider(s))
        .map(str::to_owned)
}

pub(crate) fn billing_method(value: &Value) -> Option<BillingMethod> {
    value.as_str()?;
    BillingMethod::deserialize(value).ok()
}

// A plan travels to the Hub. Never forward a free-form account label.
pub(crate) fn plan_id(value: &Value) -> Option<String> {
    let plan = text(value)?.trim().to_ascii_lowercase();
    tokonomi_core::config::bundled_plan_catalog()
        .into_iter()
        .find(|entry| entry.plan == plan)
        .map(|entry| entry.plan)
}

pub(crate) fn count(value: &Value) -> Option<u64> {
    u64::try_from(value.as_i64()?).ok()
}

pub(crate) fn optional(value: &Value) -> Option<u64> {
    if value.is_null() {
        Some(0)
    } else {
        count(value)
    }
}

pub(crate) fn time_ms(value: &Value) -> Option<Timestamp> {
    Timestamp::from_millisecond(value.as_i64()?).ok()
}

pub(crate) fn time_iso(value: &Value) -> Option<Timestamp> {
    text(value)?.parse().ok()
}

pub(crate) fn measured(
    tool: Tool,
    session: &str,
    key: &str,
    model: &str,
    timestamp: Timestamp,
    tokens: TokenCounts,
) -> Option<UsageEvent> {
    if [session, key, model].iter().any(|v| v.trim().is_empty())
        || i64::try_from(tokens.total()).is_err()
    {
        return None;
    }
    normalize_event(UsageEvent {
        event_id: compute_event_id(tool, session, key),
        tool,
        session_id: session.to_owned(),
        model: model.to_owned(),
        provider: None,
        billing_observed_us: None,
        billing_method: None,
        plan: None,
        actual_spend_nanodollars: None,
        response_hash: None,
        timestamp,
        tokens,
        project: None,
        is_subagent: false,
        subagent_id: None,
        parent_session_id: None,
    })
}

pub(crate) fn tokens(input: u64, output: u64, read: u64, write: u64, thinking: u64) -> TokenCounts {
    TokenCounts {
        input_tokens: input,
        output_tokens: output,
        cache_read_tokens: read,
        cache_write_5m_tokens: write,
        thinking_tokens: thinking,
        ..Default::default()
    }
}

pub(crate) fn net_input(input: u64, read: u64, write: u64) -> Option<u64> {
    input.checked_sub(read)?.checked_sub(write)
}
