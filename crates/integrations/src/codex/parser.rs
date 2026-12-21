use crate::sources::usage::{count, provider_id};
use std::path::Path;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use tokonomi_core::model::{
    ParseOutput, ParseWarning, TokenCounts, Tool, UsageEvent, compute_event_id, normalize_event,
};

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct CodexTotalSnapshot {
    pub input_tokens: u64,
    pub cached_input_tokens: u64,
    pub cache_write_input_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_output_tokens: u64,
    pub total_tokens: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct CodexCheckpoint {
    #[serde(default)]
    pub forked_from_id: Option<String>,
    #[serde(default)]
    pub identity_version: u8,
    #[serde(default)]
    pub limits_scanned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    pub session_id: Option<String>,
    pub active_model: Option<String>,
    pub is_subagent: bool,
    pub subagent_id: Option<String>,
    pub last_total: Option<CodexTotalSnapshot>,
    pub event_seq: u64,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub parent_session_id: Option<String>,
}

pub fn is_codex_archived_path(path: &Path) -> bool {
    path.components()
        .any(|component| component.as_os_str() == "archived_sessions")
}

fn non_empty_str(val: Option<&Value>) -> Option<&str> {
    val.and_then(Value::as_str).filter(|s| !s.is_empty())
}

pub fn parent_thread_id(payload: &Value) -> Option<&str> {
    non_empty_str(payload.get("parent_thread_id")).or_else(|| {
        non_empty_str(payload.pointer("/source/subagent/thread_spawn/parent_thread_id"))
    })
}

fn extract_subagent_label(subagent_val: &Value) -> Option<String> {
    match subagent_val {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Object(map) => {
            if let Some(spawn) = map.get("thread_spawn") {
                return non_empty_str(spawn.get("agent_nickname")).map(str::to_owned);
            }
            if let Some(other) = non_empty_str(map.get("other")) {
                return Some(other.to_owned());
            }
            for (k, v) in map {
                if let Some(s) = extract_subagent_label(v) {
                    return Some(s);
                }
                if !k.is_empty() {
                    return Some(k.clone());
                }
            }
            None
        }
        _ => None,
    }
}

fn parse_usage_snapshot(val: &Value) -> CodexTotalSnapshot {
    CodexTotalSnapshot {
        input_tokens: val.get("input_tokens").and_then(Value::as_u64).unwrap_or(0),
        cached_input_tokens: val
            .get("cached_input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        cache_write_input_tokens: val
            .get("cache_write_input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        output_tokens: val
            .get("output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        reasoning_output_tokens: val
            .get("reasoning_output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        total_tokens: val.get("total_tokens").and_then(Value::as_u64).unwrap_or(0),
    }
}

pub fn parse_codex_bytes(
    bytes: &[u8],
    start_offset: u64,
    checkpoint: CodexCheckpoint,
) -> ParseOutput<CodexCheckpoint> {
    parse_with_limits(bytes, start_offset, checkpoint, &mut Vec::new())
}

pub(super) fn parse_with_limits(
    bytes: &[u8],
    start_offset: u64,
    mut checkpoint: CodexCheckpoint,
    limits: &mut Vec<tokonomi_store::PlanUsage>,
) -> ParseOutput<CodexCheckpoint> {
    checkpoint.limits_scanned = true;
    checkpoint.identity_version = 2;
    let start = usize::try_from(start_offset)
        .unwrap_or(bytes.len())
        .min(bytes.len());
    let mut events = Vec::new();
    let mut warnings = Vec::new();

    let mut cursor = start;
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

        let value: Value = match serde_json::from_slice(line) {
            Ok(parsed) => parsed,
            Err(err) => {
                warnings.push(ParseWarning {
                    line: Some(line_no),
                    message: err.to_string(),
                });
                continue;
            }
        };

        let Some(record_type) = value.get("type").and_then(Value::as_str) else {
            continue;
        };
        let Some(payload) = value.get("payload") else {
            continue;
        };

        match record_type {
            "session_meta" => {
                if let Some(sid) = non_empty_str(payload.get("id"))
                    .or_else(|| non_empty_str(payload.get("session_id")))
                {
                    checkpoint.session_id = Some(sid.to_owned());
                }

                checkpoint.forked_from_id =
                    non_empty_str(payload.get("forked_from_id")).map(str::to_owned);
                let subagent_field = payload
                    .get("source")
                    .and_then(Value::as_object)
                    .and_then(|obj| obj.get("subagent"))
                    .filter(|v| !v.is_null());
                let parent = parent_thread_id(payload);
                let has_parent = parent.is_some();
                checkpoint.provider = provider_id(&payload["model_provider"]);
                checkpoint.project = non_empty_str(payload.get("cwd")).map(str::to_owned);
                checkpoint.parent_session_id = parent.map(str::to_owned);

                if subagent_field.is_some() || has_parent {
                    checkpoint.is_subagent = true;
                    let label = subagent_field
                        .and_then(extract_subagent_label)
                        .or_else(|| checkpoint.session_id.clone());
                    if label.is_some() {
                        checkpoint.subagent_id = label;
                    }
                }
            }
            "turn_context" => {
                if let Some(provider) = payload.get("model_provider") {
                    checkpoint.provider = provider_id(provider);
                }
                let model = non_empty_str(payload.get("model")).or_else(|| {
                    non_empty_str(
                        payload
                            .get("collaboration_mode")
                            .and_then(|cm| cm.get("settings"))
                            .and_then(|s| s.get("model")),
                    )
                });
                if let Some(model) = model {
                    checkpoint.active_model = Some(model.to_owned());
                }
            }
            "event_msg" => {
                if payload.get("type").and_then(Value::as_str) != Some("token_count") {
                    continue;
                }
                if let Some(rate) = payload.get("rate_limits")
                    && (rate["limit_id"].is_null() || rate["limit_id"] == "codex")
                    && let Some(time) = value["timestamp"]
                        .as_str()
                        .and_then(|s| s.parse::<Timestamp>().ok())
                {
                    limits.extend(["primary", "secondary"].into_iter().filter_map(|key| {
                        let w = &rate[key];
                        tokonomi_store::PlanUsage::new(
                            Tool::Codex,
                            w["window_minutes"].as_i64()?,
                            time.as_second(),
                            w["resets_at"].as_i64()?,
                            crate::sources::usage::basis_points(&w["used_percent"])?,
                        )
                    }));
                }
                let Some(info) = payload.get("info").filter(|v| v.is_object()) else {
                    continue;
                };

                if let Some(total_val) = info.get("total_token_usage").filter(|v| v.is_object()) {
                    let snapshot = parse_usage_snapshot(total_val);
                    if checkpoint.last_total == Some(snapshot) {
                        continue;
                    }
                    checkpoint.last_total = Some(snapshot);
                }

                let Some(last_val) = info.get("last_token_usage").filter(|v| v.is_object()) else {
                    continue;
                };
                let raw = parse_usage_snapshot(last_val);
                let includes_reasoning = info
                    .get("last_usage_includes_reasoning")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);

                let output_tokens = if includes_reasoning {
                    raw.output_tokens
                        .saturating_sub(raw.reasoning_output_tokens)
                } else {
                    raw.output_tokens
                };
                let tokens = TokenCounts {
                    input_tokens: raw.input_tokens.saturating_sub(raw.cached_input_tokens),
                    output_tokens,
                    thinking_tokens: raw.reasoning_output_tokens,
                    cache_read_tokens: raw.cached_input_tokens,
                    cache_write_5m_tokens: raw.cache_write_input_tokens,
                    cache_write_1h_tokens: 0,
                };

                if tokens.is_zero() {
                    continue;
                }

                let seq = checkpoint.event_seq;
                checkpoint.event_seq = checkpoint.event_seq.saturating_add(1);

                let session_id = checkpoint
                    .session_id
                    .clone()
                    .unwrap_or_else(|| "unknown".to_owned());
                let model = checkpoint
                    .active_model
                    .clone()
                    .unwrap_or_else(|| "unknown".to_owned());
                let timestamp = value
                    .get("timestamp")
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse::<Timestamp>().ok())
                    .unwrap_or(Timestamp::UNIX_EPOCH);

                // Ordinals restart in independent segments of the same rollout.
                let native = non_empty_str(payload.get("response_id"))
                    .or_else(|| non_empty_str(info.get("response_id")));
                let evidence = if let Some(id) = native {
                    Some(format!("id:{id}"))
                } else if timestamp != Timestamp::UNIX_EPOCH
                    && info.get("total_token_usage").is_some_and(Value::is_object)
                {
                    Some(format!(
                        "usage:{timestamp}:{}:{}",
                        serde_json::to_string(&checkpoint.last_total).unwrap_or_default(),
                        serde_json::to_string(&raw).unwrap_or_default()
                    ))
                } else {
                    None
                };
                let key = evidence.clone().unwrap_or_else(|| {
                    if timestamp == Timestamp::UNIX_EPOCH {
                        format!("seq:{seq}")
                    } else {
                        format!("seq:{seq}:{timestamp}")
                    }
                });
                let response_hash =
                    evidence
                        .as_ref()
                        .filter(|_| session_id != "unknown")
                        .map(|key| {
                            compute_event_id(
                                Tool::Codex,
                                checkpoint.forked_from_id.as_deref().unwrap_or(&session_id),
                                key,
                            )
                        });
                let event = UsageEvent {
                    provider: checkpoint.provider.clone(),
                    billing_observed_us: None,
                    actual_spend_nanodollars: count(&payload["actual_spend_nanodollars"]),
                    response_hash,
                    event_id: compute_event_id(Tool::Codex, &session_id, &key),
                    tool: Tool::Codex,
                    model,
                    session_id,
                    is_subagent: checkpoint.is_subagent,
                    subagent_id: checkpoint.subagent_id.clone(),
                    timestamp,
                    tokens,
                    project: checkpoint.project.clone(),
                    parent_session_id: checkpoint.parent_session_id.clone(),
                };

                if let Some(normalized) = normalize_event(event) {
                    events.push(normalized);
                }
            }
            _ => {}
        }
    }

    ParseOutput {
        events,
        warnings,
        next_offset: u64::try_from(cursor).unwrap_or(start_offset),
        checkpoint,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_without_tokens_ignore_other_buckets_and_partial_lines() {
        let line = r#"{"timestamp":"2026-01-01T00:00:00Z","type":"event_msg","payload":{"type":"token_count","rate_limits":{"limit_id":"codex","primary":{"window_minutes":300,"used_percent":33.5,"resets_at":1767229200}}}}"#;
        let other = line.replace("codex", "review");
        let input = format!("{line}\n{other}\n{line}");
        let mut limits = Vec::new();
        let result =
            parse_with_limits(input.as_bytes(), 0, CodexCheckpoint::default(), &mut limits);
        assert!(result.events.is_empty());
        assert_eq!(limits.len(), 1);
        assert_eq!(limits[0].used_bps, 3350);
    }

    #[test]
    fn null_subagent_source_is_not_a_subagent() {
        let doc = concat!(
            r#"{"type":"session_meta","payload":{"id":"s","source":{"subagent":null}}}"#,
            "\n",
            r#"{"type":"turn_context","payload":{"model":"gpt-5"}}"#,
            "\n",
            r#"{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2},"last_token_usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2}}}}"#,
            "\n",
        );
        let out = parse_codex_bytes(doc.as_bytes(), 0, CodexCheckpoint::default());
        assert_eq!(out.events.len(), 1);
        assert!(!out.events[0].is_subagent);
    }
}
