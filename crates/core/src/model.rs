use std::str::FromStr;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use ts_rs::TS;

#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename = "ToolId")]
pub enum Tool {
    ClaudeCode,
    Codex,
    Antigravity,
}

#[derive(Clone, Debug, Eq, PartialEq, Error)]
#[error("unknown tool: {0}")]
pub struct ParseToolError(pub String);

impl Tool {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude_code",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
        }
    }
}

impl FromStr for Tool {
    type Err = ParseToolError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "claude_code" | "claude-code" | "claude" => Ok(Self::ClaudeCode),
            "codex" | "openai_codex" | "openai-codex" => Ok(Self::Codex),
            "antigravity" | "agy" => Ok(Self::Antigravity),
            _ => Err(ParseToolError(s.to_owned())),
        }
    }
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, TS)]
pub struct TokenCounts {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub thinking_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_5m_tokens: u64,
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

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct UsageEvent {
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

    UsageEvent {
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
