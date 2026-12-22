use std::collections::BTreeMap;
use std::path::Path;

use crate::sources::usage::{count, provider_id};
use jiff::Timestamp;
use serde::Deserialize;
use serde_json::Value;

use tokonomi_core::model::{
    ParseOutput, ParseWarning, TokenCounts, Tool, UsageEvent, compute_event_id, merge_events,
    normalize_event,
};

pub fn status_limits(value: &serde_json::Value, observed: i64) -> Vec<tokonomi_store::PlanUsage> {
    [("five_hour", 300), ("seven_day", 10080)]
        .into_iter()
        .filter_map(|(key, minutes)| {
            let w = &value["rate_limits"][key];
            tokonomi_store::PlanUsage::new(
                Tool::ClaudeCode,
                minutes,
                observed,
                w["resets_at"].as_i64()?,
                crate::sources::usage::basis_points(&w["used_percentage"])?,
            )
        })
        .collect()
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ClaudeParseContext {
    pub path_is_subagent: bool,
    pub fallback_session_id: String,
    pub fallback_subagent_id: Option<String>,
}

#[derive(Deserialize)]
struct RawClaudeLine {
    #[serde(rename = "type")]
    record_type: Option<String>,
    #[serde(rename = "sessionId")]
    session_id: Option<String>,
    #[serde(rename = "isSidechain")]
    is_sidechain: Option<bool>,
    #[serde(rename = "agentId")]
    agent_id: Option<String>,
    #[serde(rename = "requestId")]
    request_id: Option<String>,
    cwd: Option<String>,
    timestamp: Option<String>,
    message: Option<RawClaudeMessage>,
}

#[derive(Deserialize)]
struct RawClaudeMessage {
    #[serde(default)]
    provider: Value,
    #[serde(default)]
    actual_spend_nanodollars: Value,
    id: Option<String>,
    model: Option<String>,
    usage: Option<RawClaudeUsage>,
}

#[derive(Deserialize)]
struct RawClaudeUsage {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    cache_creation: Option<RawCacheCreation>,
    output_tokens_details: Option<RawOutputTokensDetails>,
}

#[derive(Deserialize)]
struct RawCacheCreation {
    ephemeral_5m_input_tokens: Option<u64>,
    ephemeral_1h_input_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct RawOutputTokensDetails {
    thinking_tokens: Option<u64>,
}

pub fn is_claude_subagent_path(path: &Path) -> bool {
    path.parent().is_some_and(|parent| {
        parent
            .components()
            .any(|component| component.as_os_str() == "subagents")
    })
}

pub fn parse_claude_bytes(
    bytes: &[u8],
    start_offset: u64,
    ctx: &ClaudeParseContext,
) -> ParseOutput<()> {
    let start = usize::try_from(start_offset)
        .unwrap_or(bytes.len())
        .min(bytes.len());
    parse_claude_tail(
        &bytes[start..],
        u64::try_from(start).unwrap_or(start_offset),
        ctx,
    )
}

pub fn parse_claude_tail(
    bytes: &[u8],
    base_offset: u64,
    ctx: &ClaudeParseContext,
) -> ParseOutput<()> {
    let mut events: Vec<UsageEvent> = Vec::new();
    let mut event_indices: BTreeMap<String, usize> = BTreeMap::new();
    let mut warnings: Vec<ParseWarning> = Vec::new();

    let mut cursor = 0;
    let mut line_no: usize = 0;

    while let Some(rel_nl) = bytes[cursor..].iter().position(|&b| b == b'\n') {
        let line_start = cursor;
        let line_end = cursor + rel_nl;
        cursor = line_end + 1;
        line_no += 1;

        let mut line = &bytes[line_start..line_end];
        if line.ends_with(b"\r") {
            line = &line[..line.len() - 1];
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }

        let record: RawClaudeLine = match serde_json::from_slice(line) {
            Ok(parsed) => parsed,
            Err(err) => {
                warnings.push(ParseWarning {
                    line: Some(line_no),
                    message: err.to_string(),
                });
                continue;
            }
        };

        if record.record_type.as_deref() != Some("assistant") {
            continue;
        }
        let Some(message) = record.message else {
            continue;
        };
        let Some(model) = message
            .model
            .filter(|m| !m.is_empty() && m != "<synthetic>")
        else {
            continue;
        };
        let Some(usage) = message.usage else {
            continue;
        };

        let thinking_tokens = usage
            .output_tokens_details
            .as_ref()
            .and_then(|d| d.thinking_tokens)
            .unwrap_or(0);
        let output_tokens = usage
            .output_tokens
            .unwrap_or(0)
            .saturating_sub(thinking_tokens);
        let (cache_write_5m_tokens, cache_write_1h_tokens) = match &usage.cache_creation {
            Some(cc)
                if cc.ephemeral_5m_input_tokens.unwrap_or(0) > 0
                    || cc.ephemeral_1h_input_tokens.unwrap_or(0) > 0 =>
            {
                (
                    cc.ephemeral_5m_input_tokens.unwrap_or(0),
                    cc.ephemeral_1h_input_tokens.unwrap_or(0),
                )
            }
            _ => (usage.cache_creation_input_tokens.unwrap_or(0), 0),
        };

        let tokens = TokenCounts {
            input_tokens: usage.input_tokens.unwrap_or(0),
            output_tokens,
            thinking_tokens,
            cache_read_tokens: usage.cache_read_input_tokens.unwrap_or(0),
            cache_write_5m_tokens,
            cache_write_1h_tokens,
        };

        let session_id = record
            .session_id
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| ctx.fallback_session_id.clone());

        let record_agent_id = record.agent_id.filter(|s| !s.is_empty());
        let is_subagent = ctx.path_is_subagent
            || record.is_sidechain.unwrap_or(false)
            || record_agent_id.is_some();
        let subagent_id = if is_subagent {
            record_agent_id.or_else(|| {
                ctx.fallback_subagent_id
                    .as_ref()
                    .filter(|s| !s.is_empty())
                    .cloned()
            })
        } else {
            None
        };

        let native_key = match (
            message.id.as_deref().filter(|s| !s.is_empty()),
            record.request_id.as_deref().filter(|s| !s.is_empty()),
        ) {
            (Some(msg_id), Some(req_id)) => format!("{msg_id}:{req_id}"),
            (Some(msg_id), None) => format!("{msg_id}:"),
            (None, Some(req_id)) => format!(":{req_id}"),
            (None, None) => format!(
                "offset:{}",
                base_offset.saturating_add(u64::try_from(line_start).unwrap_or(u64::MAX))
            ),
        };

        let timestamp = record
            .timestamp
            .as_deref()
            .and_then(|s| s.parse::<Timestamp>().ok())
            .unwrap_or(Timestamp::UNIX_EPOCH);

        let event = UsageEvent {
            provider: provider_id(&message.provider),
            billing_observed_us: None,
            actual_spend_nanodollars: count(&message.actual_spend_nanodollars),
            response_hash: message
                .id
                .as_deref()
                .zip(record.request_id.as_deref())
                .filter(|(message, request)| !message.is_empty() && !request.is_empty())
                .map(|(message, request)| compute_event_id(Tool::ClaudeCode, message, request)),
            event_id: compute_event_id(Tool::ClaudeCode, &session_id, &native_key),
            tool: Tool::ClaudeCode,
            model,
            session_id,
            is_subagent,
            subagent_id,
            timestamp,
            tokens,
            project: record.cwd.filter(|s| !s.is_empty()),
            parent_session_id: None,
        };

        let Some(event) = normalize_event(event) else {
            continue;
        };

        if let Some(&idx) = event_indices.get(&event.event_id) {
            events[idx] = merge_events(&events[idx], &event);
        } else {
            let idx = events.len();
            event_indices.insert(event.event_id.clone(), idx);
            events.push(event);
        }
    }

    ParseOutput {
        events,
        warnings,
        next_offset: base_offset.saturating_add(u64::try_from(cursor).unwrap_or(u64::MAX)),
        checkpoint: (),
    }
}
