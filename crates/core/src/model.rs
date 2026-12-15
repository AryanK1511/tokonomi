use std::str::FromStr;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use ts_rs::TS;

/// Validated inline wire ID. Reading historical data never requires its parser.
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, TS)]
#[ts(export, rename = "ToolId", type = "string")]
pub struct Tool([u8; 64]);

#[derive(Clone, Debug, Eq, PartialEq, Error)]
#[error("invalid tool ID: {0}")]
pub struct ParseToolError(pub String);

// Archive codecs and the original public constants survive even if a reader is removed.
macro_rules! archive_formats {
    ($($constant:ident => $codec:ident($id:literal)),+ $(,)?) => {
        #[derive(Copy, Clone, Debug, Eq, PartialEq)]
        pub enum TraceFormat {
            $($codec),+
        }

        #[allow(non_upper_case_globals, reason = "preserve the original public Tool constants")]
        impl Tool {
            $(pub const $constant: Self = Self::literal($id);)+

            pub fn archive_format(self) -> Option<TraceFormat> {
                match self {
                    $(Self::$constant => Some(TraceFormat::$codec),)+
                    _ => None,
                }
            }
        }
    };
}

archive_formats!(
    ClaudeCode => ClaudeJsonl("claude_code"),
    Codex => CodexJsonl("codex"),
    Antigravity => AntigravityDb("antigravity"),
);

impl Tool {
    pub const fn matches_literal(self, id: &str) -> bool {
        let other = Self::literal(id);
        let mut index = 0;
        while index < self.0.len() {
            if self.0[index] != other.0[index] {
                return false;
            }
            index += 1;
        }
        true
    }

    pub const fn literal(id: &str) -> Self {
        let bytes = id.as_bytes();
        assert!(!bytes.is_empty() && bytes.len() <= 64 && bytes[0].is_ascii_lowercase());
        let mut i = 1;
        while i < bytes.len() {
            assert!(bytes[i].is_ascii_lowercase() || bytes[i].is_ascii_digit() || bytes[i] == b'_');
            i += 1;
        }
        Self::from_bytes(bytes)
    }

    const fn from_bytes(id: &[u8]) -> Self {
        let mut bytes = [0; 64];
        let mut i = 0;
        while i < id.len() {
            bytes[i] = id[i];
            i += 1;
        }
        Self(bytes)
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0)
            .unwrap_or_default()
            .trim_end_matches('\0')
    }
}

pub(crate) fn valid_integration_id(s: &str) -> bool {
    s.len() <= 64
        && s.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

impl FromStr for Tool {
    type Err = ParseToolError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if valid_integration_id(s) {
            Ok(Self::from_bytes(s.as_bytes()))
        } else {
            Err(ParseToolError(s.to_string()))
        }
    }
}

impl std::fmt::Debug for Tool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for Tool {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Tool {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, TS)]
pub struct TokenCounts {
    #[ts(type = "number | bigint")]
    pub input_tokens: u64,
    #[ts(type = "number | bigint")]
    pub output_tokens: u64,
    #[ts(type = "number | bigint")]
    pub thinking_tokens: u64,
    #[ts(type = "number | bigint")]
    pub cache_read_tokens: u64,
    #[ts(type = "number | bigint")]
    pub cache_write_5m_tokens: u64,
    #[ts(type = "number | bigint")]
    pub cache_write_1h_tokens: u64,
}

impl TokenCounts {
    pub fn total(&self) -> u64 {
        self.input_tokens
            .saturating_add(self.output_tokens)
            .saturating_add(self.thinking_tokens)
            .saturating_add(self.cache_read_tokens)
            .saturating_add(self.cache_write_5m_tokens)
            .saturating_add(self.cache_write_1h_tokens)
    }

    pub fn is_zero(&self) -> bool {
        self.input_tokens == 0
            && self.output_tokens == 0
            && self.thinking_tokens == 0
            && self.cache_read_tokens == 0
            && self.cache_write_5m_tokens == 0
            && self.cache_write_1h_tokens == 0
    }

    pub fn max_with(&self, other: &Self) -> Self {
        Self {
            input_tokens: self.input_tokens.max(other.input_tokens),
            output_tokens: self.output_tokens.max(other.output_tokens),
            thinking_tokens: self.thinking_tokens.max(other.thinking_tokens),
            cache_read_tokens: self.cache_read_tokens.max(other.cache_read_tokens),
            cache_write_5m_tokens: self.cache_write_5m_tokens.max(other.cache_write_5m_tokens),
            cache_write_1h_tokens: self.cache_write_1h_tokens.max(other.cache_write_1h_tokens),
        }
    }

    pub fn saturating_add(&self, other: &Self) -> Self {
        Self {
            input_tokens: self.input_tokens.saturating_add(other.input_tokens),
            output_tokens: self.output_tokens.saturating_add(other.output_tokens),
            thinking_tokens: self.thinking_tokens.saturating_add(other.thinking_tokens),
            cache_read_tokens: self
                .cache_read_tokens
                .saturating_add(other.cache_read_tokens),
            cache_write_5m_tokens: self
                .cache_write_5m_tokens
                .saturating_add(other.cache_write_5m_tokens),
            cache_write_1h_tokens: self
                .cache_write_1h_tokens
                .saturating_add(other.cache_write_1h_tokens),
        }
    }
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentFilter {
    #[default]
    All,
    Only,
    Exclude,
}

impl SubagentFilter {
    pub fn is_subagent(self) -> Option<bool> {
        match self {
            Self::All => None,
            Self::Only => Some(true),
            Self::Exclude => Some(false),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum BillingMethod {
    Api,
    Subscription,
}

/// A sparse snapshot may inherit billing evidence from an earlier response record.
/// Absent fields use the event timestamp, so ordinary events need no extra payload.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct BillingObservedUs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    method: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plan: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    charge: Option<i64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct UsageEvent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billing_observed_us: Option<Box<BillingObservedUs>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billing_method: Option<BillingMethod>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_spend_nanodollars: Option<u64>,
    pub event_id: String,
    pub tool: Tool,
    pub model: String,
    pub session_id: String,
    pub is_subagent: bool,
    pub subagent_id: Option<String>,
    pub timestamp: Timestamp,
    pub tokens: TokenCounts,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub parent_session_id: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ParseWarning {
    pub line: Option<usize>,
    pub message: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ParseOutput<C = ()> {
    pub events: Vec<UsageEvent>,
    pub warnings: Vec<ParseWarning>,
    pub next_offset: u64,
    pub checkpoint: C,
}

pub fn compute_event_id(tool: Tool, session_id: &str, native_key: &str) -> String {
    hash_fields(&[tool.as_str(), session_id, native_key])
}

pub(crate) fn hash_fields(fields: &[&str]) -> String {
    let mut payload = Vec::new();
    for field in fields {
        let len = u64::try_from(field.len()).unwrap_or(u64::MAX);
        payload.extend_from_slice(&len.to_be_bytes());
        payload.extend_from_slice(field.as_bytes());
    }
    sha256_hex(&payload)
}

fn is_known_value(value: &str) -> bool {
    !value.is_empty() && !value.eq_ignore_ascii_case("unknown")
}

fn pick_preferred_string(existing: &str, incoming: &str, incoming_is_newer: bool) -> String {
    let existing_known = is_known_value(existing);
    let incoming_known = is_known_value(incoming);
    if existing_known && !incoming_known {
        existing.to_owned()
    } else if (incoming_known && !existing_known) || (incoming_is_newer && !incoming.is_empty()) {
        incoming.to_owned()
    } else if !existing.is_empty() {
        existing.to_owned()
    } else {
        incoming.to_owned()
    }
}

fn pick_optional(
    existing: &Option<String>,
    incoming: &Option<String>,
    incoming_is_newer: bool,
) -> Option<String> {
    let existing = existing.as_deref().filter(|s| !s.is_empty());
    let incoming = incoming.as_deref().filter(|s| !s.is_empty());
    match (existing, incoming) {
        (Some(a), Some(b)) => Some(if incoming_is_newer { b } else { a }.to_owned()),
        (a, b) => a.or(b).map(str::to_owned),
    }
}

fn latest_evidence<T: Clone>(
    existing: &UsageEvent,
    incoming: &UsageEvent,
    value: impl Fn(&UsageEvent) -> Option<&T>,
    observed: impl Fn(&BillingObservedUs) -> Option<i64>,
) -> (Option<T>, Option<i64>) {
    let latest = [existing, incoming]
        .into_iter()
        .filter_map(|e| {
            let value = value(e)?;
            let time = e.timestamp.as_microsecond();
            let at = e
                .billing_observed_us
                .as_deref()
                .and_then(&observed)
                .unwrap_or(time);
            Some((at.min(time), value))
        })
        .max_by_key(|(at, _)| *at);
    match latest {
        Some((at, value)) => {
            let event_time = existing.timestamp.max(incoming.timestamp).as_microsecond();
            (Some(value.clone()), (at < event_time).then_some(at))
        }
        None => (None, None),
    }
}

pub fn merge_events(existing: &UsageEvent, incoming: &UsageEvent) -> UsageEvent {
    let incoming_is_newer = incoming.timestamp >= existing.timestamp;
    let model = pick_preferred_string(&existing.model, &incoming.model, incoming_is_newer);
    let session_id = pick_preferred_string(
        &existing.session_id,
        &incoming.session_id,
        incoming_is_newer,
    );
    let is_subagent = existing.is_subagent || incoming.is_subagent;

    let existing_sub = existing.subagent_id.as_deref().filter(|s| !s.is_empty());
    let incoming_sub = incoming.subagent_id.as_deref().filter(|s| !s.is_empty());
    let subagent_id = match (existing_sub, incoming_sub) {
        (Some(a), Some(b)) => {
            if incoming_is_newer {
                Some(b.to_owned())
            } else {
                Some(a.to_owned())
            }
        }
        (Some(a), None) => Some(a.to_owned()),
        (None, Some(b)) => Some(b.to_owned()),
        (None, None) => None,
    };

    let (provider, provider_at) = latest_evidence(
        existing,
        incoming,
        |e| e.provider.as_ref().filter(|s| !s.is_empty()),
        |t| t.provider,
    );
    let (billing_method, method_at) = latest_evidence(
        existing,
        incoming,
        |e| e.billing_method.as_ref(),
        |t| t.method,
    );
    let (plan, plan_at) = latest_evidence(
        existing,
        incoming,
        |e| e.plan.as_ref().filter(|s| !s.is_empty()),
        |t| t.plan,
    );
    let (actual_spend_nanodollars, charge_at) = latest_evidence(
        existing,
        incoming,
        |e| e.actual_spend_nanodollars.as_ref(),
        |t| t.charge,
    );
    let observed = BillingObservedUs {
        provider: provider_at,
        method: method_at,
        plan: plan_at,
        charge: charge_at,
    };
    UsageEvent {
        billing_observed_us: (observed != BillingObservedUs::default()).then(|| Box::new(observed)),
        provider,
        billing_method,
        plan,
        actual_spend_nanodollars,
        response_hash: pick_optional(
            &existing.response_hash,
            &incoming.response_hash,
            incoming_is_newer,
        ),
        event_id: existing.event_id.clone(),
        tool: existing.tool,
        model,
        session_id,
        is_subagent,
        subagent_id,
        timestamp: existing.timestamp.max(incoming.timestamp),
        tokens: existing.tokens.max_with(&incoming.tokens),
        project: pick_optional(&existing.project, &incoming.project, incoming_is_newer),
        parent_session_id: pick_optional(
            &existing.parent_session_id,
            &incoming.parent_session_id,
            incoming_is_newer,
        ),
    }
}

pub fn normalize_event(event: UsageEvent) -> Option<UsageEvent> {
    if event.tokens.is_zero() {
        None
    } else {
        Some(event)
    }
}

pub fn sha256_hex(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}
