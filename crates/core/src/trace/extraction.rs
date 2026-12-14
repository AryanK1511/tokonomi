use crate::model::TraceFormat;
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

fn claude_doc(line: &Value, item: &Value) -> Option<(TraceDocKind, String)> {
    let role = match line["type"].as_str() {
        Some("user") => TraceDocKind::Prompt,
        Some("assistant") => TraceDocKind::Reply,
        _ => return None,
    };
    Some(match item["type"].as_str() {
        Some("text") => (role, value_text(&item["text"])),
        Some("tool_use") => {
            let name = item["name"].as_str().unwrap_or("");
            let input = item.get("input").map(Value::to_string).unwrap_or_default();
            (TraceDocKind::ToolCall, format!("{name} {input}"))
        }
        Some("tool_result") => (TraceDocKind::ToolOutput, value_text(&item["content"])),
        _ if line["message"]["content"].is_string() => (role, item.as_str()?.to_owned()),
        _ => return None,
    })
}

fn codex_doc(payload: &Value) -> Option<(TraceDocKind, String)> {
    let doc = match payload.get("type").and_then(Value::as_str) {
        Some("message") => {
            let kind = match payload.get("role").and_then(Value::as_str) {
                Some("user") => TraceDocKind::Prompt,
                Some("assistant") => TraceDocKind::Reply,
                _ => return None,
            };
            (kind, value_text(&payload["content"]))
        }
        Some("function_call") => {
            let name = payload.get("name").and_then(Value::as_str).unwrap_or("");
            let args = value_text(&payload["arguments"]);
            (TraceDocKind::ToolCall, format!("{name} {args}"))
        }
        Some("function_call_output") => (TraceDocKind::ToolOutput, value_text(&payload["output"])),
        _ => return None,
    };
    Some(doc)
}

fn visit_strings(value: &Value, visit: &mut impl FnMut(&Value)) {
    match value {
        Value::String(_) => visit(value),
        Value::Array(items) => items.iter().for_each(|v| visit_strings(v, visit)),
        Value::Object(map) => map.values().for_each(|v| visit_strings(v, visit)),
        _ => {}
    }
}

/// Visit transcript blocks in source order. Only Some documents consume an FTS ordinal.
pub fn visit_trace_blocks(
    tool: Tool,
    jsonl: &[u8],
    mut visit: impl FnMut(&Value, &Value, Option<i64>, Option<TraceDoc>),
) {
    for raw in jsonl.split(|b| *b == b'\n') {
        let Ok(line) = serde_json::from_slice::<Value>(raw) else {
            continue;
        };
        let ts = (tool.archive_format() != Some(TraceFormat::AntigravityDb))
            .then(|| timestamp_us(&line))
            .flatten();
        let mut emit = |block: &Value, doc: Option<(TraceDocKind, String)>| {
            let doc = doc
                .filter(|(_, text)| {
                    !text.is_empty() || tool.archive_format() == Some(TraceFormat::AntigravityDb)
                })
                .map(|(kind, text)| TraceDoc {
                    kind,
                    text,
                    timestamp_us: ts,
                });
            visit(&line, block, ts, doc);
        };
        match tool.archive_format() {
            Some(TraceFormat::ClaudeJsonl) => match &line["message"]["content"] {
                Value::Array(items) => {
                    for item in items {
                        emit(item, claude_doc(&line, item));
                    }
                }
                item @ Value::String(_) => emit(item, claude_doc(&line, item)),
                _ => {}
            },
            Some(TraceFormat::CodexJsonl) if line["type"] == "response_item" => {
                let payload = &line["payload"];
                emit(payload, codex_doc(payload));
            }
            Some(TraceFormat::AntigravityDb) if line["table"] == "steps" => {
                visit_strings(&line["fields"], &mut |item| {
                    emit(item, Some((TraceDocKind::Reply, value_text(item))));
                });
            }
            _ => {}
        }
    }
}

pub fn extract_trace_docs(tool: Tool, jsonl: &[u8]) -> Vec<TraceDoc> {
    let mut docs = Vec::new();
    visit_trace_blocks(tool, jsonl, |_, _, _, doc| docs.extend(doc));
    docs
}

#[cfg(test)]
mod tests {
    use super::*;

    // Covers: R-STOR-32
    #[test]
    fn claude_indexes_standalone_strings_but_only_typed_blocks_in_arrays() {
        let raw = br#"{"type":"user","message":{"content":"prompt"}}
{"type":"assistant","message":{"content":["bare",{"type":"thinking","thinking":"hidden"},{"type":"text","text":"reply"}]}}"#;
        let docs = extract_trace_docs(Tool::ClaudeCode, raw);
        assert_eq!(docs.len(), 2);
        assert_eq!(docs[0].text, "prompt");
        assert_eq!(docs[1].text, "reply");
    }

    // Covers: R-STOR-32
    #[test]
    fn only_antigravity_keeps_empty_strings_in_document_order() {
        let raw = br#"{"type":"user","message":{"content":""}}"#;
        assert!(extract_trace_docs(Tool::ClaudeCode, raw).is_empty());
        let raw = br#"{"table":"steps","fields":["","later"]}"#;
        let docs = extract_trace_docs(Tool::Antigravity, raw);
        assert_eq!(docs.len(), 2);
        assert_eq!(docs[0].text, "");
        assert_eq!(docs[1].text, "later");
    }

    // Covers: R-STOR-32
    #[test]
    fn codex_ignores_message_payloads_outside_response_items() {
        let raw =
            br#"{"type":"event_msg","payload":{"type":"message","role":"user","content":"ignored"}}
{"type":"response_item","payload":{"type":"message","role":"user","content":"indexed"}}"#;
        let docs = extract_trace_docs(Tool::Codex, raw);
        assert_eq!(docs.len(), 1);
        assert_eq!(docs[0].text, "indexed");
    }
}
