use diesel::prelude::*;
use jiff::Timestamp;
use serde_json::Value;
use tokonomi_core::model::Tool;

use super::indexing::load_chunk_text;
use super::traces::ChunkRow;
use super::{HubStore, parse_tool};
use crate::schema::trace_chunks;
use crate::{ChunkBlobStore, HubStoreError, SessionTranscript, TranscriptTurn, TranscriptTurnKind};

fn json_timestamp_us(value: &Value) -> Option<i64> {
    value
        .get("timestamp")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<Timestamp>().ok())
        .map(|t| t.as_microsecond())
}

fn json_value_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .filter_map(|i| i.get("text").and_then(Value::as_str).or_else(|| i.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn push_turn(
    turns: &mut Vec<TranscriptTurn>,
    kind: TranscriptTurnKind,
    timestamp_us: Option<i64>,
    model: Option<String>,
    tool_name: Option<String>,
    content: String,
) {
    if !content.is_empty() {
        let turn_index = turns.len();
        turns.push(TranscriptTurn {
            turn_index,
            kind,
            timestamp_us,
            model,
            tool_name,
            content,
        });
    }
}

fn extract_claude_turns(line: &Value, ts: Option<i64>, turns: &mut Vec<TranscriptTurn>) {
    let role_kind = match line.get("type").and_then(Value::as_str) {
        Some("user") => TranscriptTurnKind::Prompt,
        Some("assistant") => TranscriptTurnKind::Reply,
        _ => return,
    };
    let Some(message) = line.get("message") else {
        return;
    };
    let model = message
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let Some(content) = message.get("content") else {
        return;
    };
    match content {
        Value::String(s) => push_turn(turns, role_kind, ts, model, None, s.clone()),
        Value::Array(items) => {
            for item in items {
                match item.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        push_turn(
                            turns,
                            role_kind,
                            ts,
                            model.clone(),
                            None,
                            json_value_text(&item["text"]),
                        );
                    }
                    Some("thinking") => {
                        let text = item
                            .get("thinking")
                            .or_else(|| item.get("text"))
                            .map(json_value_text)
                            .unwrap_or_default();
                        push_turn(
                            turns,
                            TranscriptTurnKind::Thinking,
                            ts,
                            model.clone(),
                            None,
                            text,
                        );
                    }
                    Some("tool_use") => {
                        let name = item
                            .get("name")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned);
                        let input = item
                            .get("input")
                            .map(|v| {
                                serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string())
                            })
                            .unwrap_or_default();
                        let text = if input.is_empty() {
                            name.clone().unwrap_or_default()
                        } else {
                            input
                        };
                        push_turn(
                            turns,
                            TranscriptTurnKind::ToolCall,
                            ts,
                            model.clone(),
                            name,
                            text,
                        );
                    }
                    Some("tool_result") => {
                        let tool_name = item
                            .get("name")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned);
                        push_turn(
                            turns,
                            TranscriptTurnKind::ToolOutput,
                            ts,
                            None,
                            tool_name,
                            json_value_text(&item["content"]),
                        );
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

fn extract_codex_turns(line: &Value, ts: Option<i64>, turns: &mut Vec<TranscriptTurn>) {
    if line.get("type").and_then(Value::as_str) != Some("response_item") {
        return;
    }
    let Some(payload) = line.get("payload") else {
        return;
    };
    match payload.get("type").and_then(Value::as_str) {
        Some("message") => {
            let kind = match payload.get("role").and_then(Value::as_str) {
                Some("user") => TranscriptTurnKind::Prompt,
                Some("assistant") => TranscriptTurnKind::Reply,
                _ => return,
            };
            push_turn(
                turns,
                kind,
                ts,
                None,
                None,
                json_value_text(&payload["content"]),
            );
        }
        Some("reasoning") => {
            let text = payload
                .get("summary")
                .or_else(|| payload.get("content"))
                .or_else(|| payload.get("text"))
                .map(json_value_text)
                .unwrap_or_default();
            push_turn(turns, TranscriptTurnKind::Thinking, ts, None, None, text);
        }
        Some("function_call") => {
            let name = payload
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let args = json_value_text(&payload["arguments"]);
            let text = if args.is_empty() {
                name.clone().unwrap_or_default()
            } else {
                args
            };
            push_turn(turns, TranscriptTurnKind::ToolCall, ts, None, name, text);
        }
        Some("function_call_output") => {
            push_turn(
                turns,
                TranscriptTurnKind::ToolOutput,
                ts,
                None,
                None,
                json_value_text(&payload["output"]),
            );
        }
        _ => {}
    }
}

fn collect_antigravity_turns(value: &Value, turns: &mut Vec<TranscriptTurn>) {
    match value {
        Value::String(s) => push_turn(
            turns,
            TranscriptTurnKind::Reply,
            None,
            None,
            None,
            s.clone(),
        ),
        Value::Array(items) => items
            .iter()
            .for_each(|v| collect_antigravity_turns(v, turns)),
        Value::Object(map) => map
            .values()
            .for_each(|v| collect_antigravity_turns(v, turns)),
        _ => {}
    }
}

fn extract_transcript_turns(tool: Tool, raw: &[u8], turns: &mut Vec<TranscriptTurn>) {
    for line_bytes in raw.split(|b| *b == b'\n') {
        let Ok(line) = serde_json::from_slice::<Value>(line_bytes) else {
            continue;
        };
        let ts = json_timestamp_us(&line);
        match tool {
            Tool::ClaudeCode => extract_claude_turns(&line, ts, turns),
            Tool::Codex => extract_codex_turns(&line, ts, turns),
            Tool::Antigravity => {
                if line.get("table").and_then(Value::as_str) == Some("steps")
                    && let Some(fields) = line.get("fields")
                {
                    collect_antigravity_turns(fields, turns);
                }
            }
        }
    }
}

impl HubStore {
    pub fn read_session_transcript(
        &self,
        blobs: &dyn ChunkBlobStore,
        machine_id: &str,
        session_id: &str,
        tool: Option<Tool>,
    ) -> Result<Option<SessionTranscript>, HubStoreError> {
        use trace_chunks::dsl as tc;

        let mut query = tc::trace_chunks
            .filter(tc::machine_id.eq(machine_id))
            .filter(tc::session_id.eq(session_id))
            .order((tc::tool.asc(), tc::source_hash.asc(), tc::seq.asc()))
            .select(ChunkRow::as_select())
            .into_boxed();
        if let Some(t) = tool {
            query = query.filter(tc::tool.eq(t.as_str().to_owned()));
        }
        let rows: Vec<ChunkRow> = query.load(&mut *self.conn()?)?;
        let Some(first) = rows.first() else {
            return Ok(None);
        };
        let selected_tool = match tool {
            Some(t) => t,
            None => parse_tool(&first.tool)?,
        };
        let selected_tool_str = selected_tool.as_str();

        let mut turns = Vec::new();
        let mut skipped_chunks = 0u64;
        for chunk in rows.iter().filter(|c| c.tool == selected_tool_str) {
            match load_chunk_text(blobs, chunk) {
                Ok(raw) => extract_transcript_turns(selected_tool, &raw, &mut turns),
                Err(_) => skipped_chunks = skipped_chunks.saturating_add(1),
            }
        }
        Ok(Some(SessionTranscript {
            machine_id: machine_id.to_owned(),
            tool: selected_tool,
            session_id: session_id.to_owned(),
            turns,
            skipped_chunks,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcript_extractor_handles_codex_and_antigravity_formats() {
        let codex_raw = concat!(
            "{\"type\":\"response_item\",\"timestamp\":\"2026-12-10T10:00:00Z\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":[{\"text\":\"Fix bug\"}]}}\n",
            "{\"type\":\"response_item\",\"timestamp\":\"2026-12-10T10:00:01Z\",\"payload\":{\"type\":\"reasoning\",\"summary\":[{\"text\":\"Check null\"}]}}\n",
            "{\"type\":\"response_item\",\"timestamp\":\"2026-12-10T10:00:02Z\",\"payload\":{\"type\":\"function_call\",\"name\":\"shell\",\"arguments\":\"ls\"}}\n",
            "{\"type\":\"response_item\",\"timestamp\":\"2026-12-10T10:00:03Z\",\"payload\":{\"type\":\"function_call_output\",\"output\":\"Cargo.toml\"}}\n",
            "{\"type\":\"response_item\",\"timestamp\":\"2026-12-10T10:00:04Z\",\"payload\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":\"Done\"}}\n",
        );
        let mut turns = Vec::new();
        extract_transcript_turns(Tool::Codex, codex_raw.as_bytes(), &mut turns);
        assert_eq!(turns.len(), 5);
        assert_eq!(turns[0].kind, TranscriptTurnKind::Prompt);
        assert_eq!(turns[1].kind, TranscriptTurnKind::Thinking);
        assert_eq!(turns[2].kind, TranscriptTurnKind::ToolCall);
        assert_eq!(turns[2].tool_name.as_deref(), Some("shell"));
        assert_eq!(turns[3].kind, TranscriptTurnKind::ToolOutput);
        assert_eq!(turns[4].kind, TranscriptTurnKind::Reply);

        let agy_raw = concat!(
            "{\"table\":\"steps\",\"idx\":1,\"fields\":{\"1\":[\"Antigravity reply\"]}}\n",
            "{\"table\":\"gen_metadata\",\"idx\":1,\"fields\":{\"1\":[\"ignored\"]}}\n",
        );
        let mut agy_turns = Vec::new();
        extract_transcript_turns(Tool::Antigravity, agy_raw.as_bytes(), &mut agy_turns);
        assert_eq!(agy_turns.len(), 1);
        assert_eq!(agy_turns[0].kind, TranscriptTurnKind::Reply);
        assert_eq!(agy_turns[0].content, "Antigravity reply");
    }
}
