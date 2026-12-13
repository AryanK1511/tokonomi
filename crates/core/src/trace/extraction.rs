use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::Tool;

pub const TOOL_OUTPUT_INDEX_BYTES: usize = 4_096;

#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TraceDocKind {
    Prompt,
    Reply,
    ToolCall,
    ToolOutput,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TraceDoc {
    pub kind: TraceDocKind,
    pub timestamp_us: Option<i64>,
    pub text: String,
}

fn timestamp_us(value: &Value) -> Option<i64> {
    value
        .get("timestamp")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<Timestamp>().ok())
        .map(|t| t.as_microsecond())
}

fn value_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .filter_map(|i| i.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn claude_docs(line: &Value, ts: Option<i64>, docs: &mut Vec<TraceDoc>) {
    let role_kind = match line.get("type").and_then(Value::as_str) {
        Some("user") => TraceDocKind::Prompt,
        Some("assistant") => TraceDocKind::Reply,
        _ => return,
    };
    let Some(content) = line.get("message").and_then(|m| m.get("content")) else {
        return;
    };
    let mut push = |kind, text: String| {
        if !text.is_empty() {
            docs.push(TraceDoc {
                kind,
                timestamp_us: ts,
                text,
            });
        }
    };
    match content {
        Value::String(s) => push(role_kind, s.clone()),
        Value::Array(items) => {
            for item in items {
                match item.get("type").and_then(Value::as_str) {
                    Some("text") => push(role_kind, value_text(&item["text"])),
                    Some("tool_use") => {
                        let name = item.get("name").and_then(Value::as_str).unwrap_or("");
                        let input = item.get("input").map(Value::to_string).unwrap_or_default();
                        push(TraceDocKind::ToolCall, format!("{name} {input}"));
                    }
                    Some("tool_result") => {
                        push(TraceDocKind::ToolOutput, value_text(&item["content"]));
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

fn codex_docs(line: &Value, ts: Option<i64>, docs: &mut Vec<TraceDoc>) {
    if line.get("type").and_then(Value::as_str) != Some("response_item") {
        return;
    }
    let Some(payload) = line.get("payload") else {
        return;
    };
    let doc = match payload.get("type").and_then(Value::as_str) {
        Some("message") => {
            let kind = match payload.get("role").and_then(Value::as_str) {
                Some("user") => TraceDocKind::Prompt,
                Some("assistant") => TraceDocKind::Reply,
                _ => return,
            };
            (kind, value_text(&payload["content"]))
        }
        Some("function_call") => {
            let name = payload.get("name").and_then(Value::as_str).unwrap_or("");
            let args = value_text(&payload["arguments"]);
            (TraceDocKind::ToolCall, format!("{name} {args}"))
        }
        Some("function_call_output") => (TraceDocKind::ToolOutput, value_text(&payload["output"])),
        _ => return,
    };
    if !doc.1.is_empty() {
        docs.push(TraceDoc {
            kind: doc.0,
            timestamp_us: ts,
            text: doc.1,
        });
    }
}

fn collect_strings(value: &Value, docs: &mut Vec<TraceDoc>) {
    match value {
        Value::String(s) => docs.push(TraceDoc {
            kind: TraceDocKind::Reply,
            timestamp_us: None,
            text: s.clone(),
        }),
        Value::Array(items) => items.iter().for_each(|v| collect_strings(v, docs)),
        Value::Object(map) => map.values().for_each(|v| collect_strings(v, docs)),
        _ => {}
    }
}

pub fn extract_trace_docs(tool: Tool, jsonl: &[u8]) -> Vec<TraceDoc> {
    let mut docs = Vec::new();
    for raw in jsonl.split(|b| *b == b'\n') {
        let Ok(line) = serde_json::from_slice::<Value>(raw) else {
            continue;
        };
        match tool {
            Tool::ClaudeCode => claude_docs(&line, timestamp_us(&line), &mut docs),
            Tool::Codex => codex_docs(&line, timestamp_us(&line), &mut docs),
            Tool::Antigravity => {
                if line.get("table").and_then(Value::as_str) == Some("steps") {
                    if let Some(fields) = line.get("fields") {
                        collect_strings(fields, &mut docs);
                    }
                }
            }
        }
    }
    docs
}
