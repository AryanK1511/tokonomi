use diesel::prelude::*;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use tokonomi_core::model::Tool;
use tokonomi_core::model::TraceFormat;
use tokonomi_core::trace::visit_trace_blocks;

use super::indexing::load_chunk_text;
use super::{HubStore, parse_tool};
use crate::hub::{
    ChunkBlobStore, HubStoreError, SearchFilter, SessionTranscript, TraceHit, TranscriptTurn,
    TranscriptTurnKind,
};
use crate::schema::trace_chunks;
use crate::traces::ChunkRow;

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

fn extract_claude_turns(
    line: &Value,
    item: &Value,
    ts: Option<i64>,
    turns: &mut Vec<TranscriptTurn>,
) {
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
    if let Some(text) = line["message"]["content"].as_str() {
        push_turn(turns, role_kind, ts, model, None, text.to_owned());
        return;
    }
    match item.get("type").and_then(Value::as_str) {
        Some("text") => {
            push_turn(
                turns,
                role_kind,
                ts,
                model,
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
            push_turn(turns, TranscriptTurnKind::Thinking, ts, model, None, text);
        }
        Some("tool_use") => {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let input = item
                .get("input")
                .map(|v| serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string()))
                .unwrap_or_default();
            let text = if input.is_empty() {
                name.clone().unwrap_or_default()
            } else {
                input
            };
            push_turn(turns, TranscriptTurnKind::ToolCall, ts, model, name, text);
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
                model,
                tool_name,
                json_value_text(&item["content"]),
            );
        }
        _ => {}
    }
}

fn extract_codex_turns(payload: &Value, ts: Option<i64>, turns: &mut Vec<TranscriptTurn>) {
    let model = payload["model"]
        .as_str()
        .filter(|m| !m.is_empty())
        .map(str::to_owned);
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
                model,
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
            push_turn(turns, TranscriptTurnKind::Thinking, ts, model, None, text);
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
            push_turn(turns, TranscriptTurnKind::ToolCall, ts, model, name, text);
        }
        Some("function_call_output") => {
            push_turn(
                turns,
                TranscriptTurnKind::ToolOutput,
                ts,
                model,
                None,
                json_value_text(&payload["output"]),
            );
        }
        _ => {}
    }
}

fn extract_transcript_turns(
    tool: Tool,
    raw: &[u8],
    turns: &mut Vec<TranscriptTurn>,
    mut indexed: impl FnMut(usize, &TranscriptTurn),
) {
    let mut ordinal = 0;
    visit_trace_blocks(tool, raw, |line, item, ts, doc| {
        let before = turns.len();
        match tool.archive_format() {
            Some(TraceFormat::ClaudeJsonl) => extract_claude_turns(line, item, ts, turns),
            Some(TraceFormat::CodexJsonl) => extract_codex_turns(item, ts, turns),
            Some(TraceFormat::AntigravityDb) => push_turn(
                turns,
                TranscriptTurnKind::Reply,
                None,
                None,
                None,
                json_value_text(item),
            ),
            _ => return,
        }
        if doc.is_some() {
            if let Some(turn) = turns.get(before) {
                indexed(ordinal, turn);
            }
            ordinal += 1;
        }
    });
}

impl HubStore {
    pub fn search_transcript_turns(
        &self,
        blobs: &dyn ChunkBlobStore,
        query: &str,
        filter: &SearchFilter,
        limit: usize,
    ) -> Result<Vec<(TraceHit, usize, Option<String>)>, HubStoreError> {
        let hits = self.search_traces(query, filter, limit)?;
        self.resolve_turns(blobs, hits)
    }

    pub fn search_scoped_turns(
        &self,
        blobs: &dyn ChunkBlobStore,
        query: &str,
        filter: &SearchFilter,
        limit: usize,
        scope: &BTreeSet<(String, Tool, String)>,
    ) -> Result<Vec<(TraceHit, usize, Option<String>)>, HubStoreError> {
        if scope.is_empty() {
            return Ok(Vec::new());
        }
        let hits = self.search_hits(query, filter, limit, Some(scope))?;
        self.resolve_turns(blobs, hits)
    }

    fn resolve_turns(
        &self,
        blobs: &dyn ChunkBlobStore,
        hits: Vec<TraceHit>,
    ) -> Result<Vec<(TraceHit, usize, Option<String>)>, HubStoreError> {
        use trace_chunks::dsl as tc;
        let mut positions = vec![None; hits.len()];
        let mut sessions = BTreeMap::new();
        for (rank, hit) in hits.iter().enumerate() {
            sessions
                .entry((&hit.machine_id, hit.tool, &hit.session_id))
                .or_insert_with(BTreeMap::new)
                .insert((hit.source_hash.as_str(), hit.seq, hit.doc_ordinal), rank);
        }
        // shortcut: late hits scan a session prefix once, persist chunk turn counts if this dominates search latency.
        for ((machine, tool, session), targets) in sessions {
            let Some((&(last_hash, last_seq, _), _)) = targets.last_key_value() else {
                continue;
            };
            let rows = tc::trace_chunks
                .filter(tc::machine_id.eq(machine))
                .filter(tc::tool.eq(tool.as_str()))
                .filter(tc::session_id.eq(session))
                .filter(
                    tc::source_hash.lt(last_hash).or(tc::source_hash
                        .eq(last_hash)
                        .and(tc::seq.le(super::to_i64(last_seq)))),
                )
                .order((tc::source_hash.asc(), tc::seq.asc()))
                .select(ChunkRow::as_select())
                .load(&mut *self.conn()?)?;
            let mut offset = 0;
            let mut turns = Vec::new();
            for chunk in rows {
                let Ok(raw) = load_chunk_text(blobs, &chunk) else {
                    continue;
                };
                turns.clear();
                extract_transcript_turns(tool, &raw, &mut turns, |ordinal, turn| {
                    if let Some(&rank) = targets.get(&(
                        chunk.source_hash.as_str(),
                        super::to_u64(chunk.seq),
                        ordinal,
                    )) {
                        positions[rank] = Some((offset + turn.turn_index, turn.model.clone()));
                    }
                });
                offset += turns.len();
            }
        }
        // A missing or corrupt hit chunk has no selectable transcript turn.
        Ok(hits
            .into_iter()
            .zip(positions)
            .filter_map(|(hit, pos)| pos.map(|(index, model)| (hit, index, model)))
            .collect())
    }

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
                Ok(raw) => extract_transcript_turns(selected_tool, &raw, &mut turns, |_, _| {}),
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
    fn ranked_hits_resolve_to_session_turns() -> Result<(), Box<dyn std::error::Error>> {
        use crate::hub::{ChunkUpload, LocalFsBlobStore, NewMachine};
        use tokonomi_core::trace::{compute_source_hash, encode_chunk};
        let dir = tempfile::tempdir()?;
        let store = HubStore::open(&dir.path().join("tokonomi.sqlite"))?;
        let blobs = LocalFsBlobStore::new(dir.path());
        let machine = "m_AAAAAAAAAAAAAAAAAAAAAA";
        store.create_machine(&NewMachine {
            machine_id: machine.into(),
            hostname: "test".into(),
            secret_hash: vec![1; 32],
            created_at_us: 1,
        })?;
        let tool = Tool::ClaudeCode;
        for (session, seq, raw) in [
            (
                "one",
                1,
                r#"{"type":"assistant","message":{"model":"actual","content":[{"type":"text","text":"repeat"},{"type":"thinking","thinking":"hidden"},{"type":"text","text":"repeat"},{"type":"text","text":"unique"}]}}"#,
            ),
            (
                "two",
                0,
                r#"{"type":"user","message":{"content":"repeat in a much longer prompt"}}"#,
            ),
            ("one", 0, r#"{"type":"user","message":{"content":"intro"}}"#),
        ] {
            let encoded = encode_chunk(raw.as_bytes())?;
            store.put_trace_chunk(
                &blobs,
                &ChunkUpload {
                    machine_id: machine.into(),
                    tool,
                    session_id: session.into(),
                    source_hash: compute_source_hash(tool, session, None, 1),
                    seq,
                    sha256: encoded.sha256,
                    compressed: encoded.compressed,
                    parser_version: 1,
                },
            )?;
        }
        store.index_pending(&blobs, 1)?;
        let search = |q| store.search_transcript_turns(&blobs, q, &SearchFilter::default(), 200);
        let hits = search("unique")?;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].1, 4);
        assert_eq!(hits[0].2.as_deref(), Some("actual"));
        let hits = search("repeat")?;
        assert_eq!(
            hits.iter()
                .map(|(h, i, _)| (h.session_id.as_str(), *i))
                .collect::<Vec<_>>(),
            [("one", 1), ("one", 3), ("two", 0)]
        );
        for (hit, index, model) in hits {
            let transcript = store
                .read_session_transcript(&blobs, machine, &hit.session_id, Some(tool))?
                .ok_or("missing transcript")?;
            assert_eq!(transcript.turns[index].content, hit.snippet);
            assert_eq!(transcript.turns[index].model, model);
        }
        Ok(())
    }

    #[test]
    fn empty_leaves_and_unindexed_blocks_keep_document_ordinals() {
        for (tool, raw, expected) in [
            (
                Tool::Antigravity,
                r#"{"table":"steps","fields":["","target"]}"#,
                (1, 0),
            ),
            (
                Tool::Codex,
                concat!(
                    r#"{"type":"response_item","payload":{"type":"reasoning","summary":"hidden"}}"#,
                    "\n",
                    r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":["unindexed"]}}"#,
                    "\n",
                    r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":"target"}}"#
                ),
                (0, 2),
            ),
        ] {
            let mut positions = Vec::new();
            extract_transcript_turns(tool, raw.as_bytes(), &mut Vec::new(), |ordinal, turn| {
                positions.push((ordinal, turn.turn_index))
            });
            assert_eq!(positions, [expected]);
        }
    }

    #[test]
    fn transcript_extractor_handles_codex_and_antigravity_formats() {
        let codex_raw = concat!(
            "{\"type\":\"response_item\",\"timestamp\":\"2026-12-10T10:00:00Z\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":[{\"text\":\"Fix bug\"}]}}\n",
            "{\"type\":\"response_item\",\"timestamp\":\"2026-12-10T10:00:01Z\",\"payload\":{\"type\":\"reasoning\",\"summary\":[{\"text\":\"Check null\"}]}}\n",
            "{\"type\":\"response_item\",\"timestamp\":\"2026-12-10T10:00:02Z\",\"payload\":{\"type\":\"function_call\",\"name\":\"shell\",\"arguments\":\"ls\"}}\n",
            "{\"type\":\"response_item\",\"timestamp\":\"2026-12-10T10:00:03Z\",\"payload\":{\"type\":\"function_call_output\",\"output\":\"Cargo.toml\"}}\n",
            "{\"type\":\"response_item\",\"timestamp\":\"2026-12-10T10:00:04Z\",\"payload\":{\"type\":\"message\",\"role\":\"assistant\",\"model\":\"explicit\",\"content\":\"Done\"}}\n",
        );
        let mut turns = Vec::new();
        extract_transcript_turns(Tool::Codex, codex_raw.as_bytes(), &mut turns, |_, _| {});
        assert_eq!(turns.len(), 5);
        assert_eq!(turns[0].kind, TranscriptTurnKind::Prompt);
        assert_eq!(turns[1].kind, TranscriptTurnKind::Thinking);
        assert_eq!(turns[2].kind, TranscriptTurnKind::ToolCall);
        assert_eq!(turns[2].tool_name.as_deref(), Some("shell"));
        assert_eq!(turns[3].kind, TranscriptTurnKind::ToolOutput);
        assert_eq!(turns[4].kind, TranscriptTurnKind::Reply);
        assert_eq!(turns[4].model.as_deref(), Some("explicit"));

        let agy_raw = concat!(
            "{\"table\":\"steps\",\"idx\":1,\"fields\":{\"1\":[\"Antigravity reply\"]}}\n",
            "{\"table\":\"gen_metadata\",\"idx\":1,\"fields\":{\"1\":[\"ignored\"]}}\n",
        );
        let mut agy_turns = Vec::new();
        extract_transcript_turns(
            Tool::Antigravity,
            agy_raw.as_bytes(),
            &mut agy_turns,
            |_, _| {},
        );
        assert_eq!(agy_turns.len(), 1);
        assert_eq!(agy_turns[0].kind, TranscriptTurnKind::Reply);
        assert_eq!(agy_turns[0].content, "Antigravity reply");
    }
}
