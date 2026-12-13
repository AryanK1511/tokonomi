use std::collections::{BTreeSet, VecDeque};
use std::fmt;
use std::path::Path;
use std::str::FromStr;
use std::sync::{Mutex, MutexGuard};

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Nullable, Text};
use diesel::sqlite::{Sqlite, SqliteConnection};
use jiff::Timestamp;
use serde_json::Value;
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent, merge_events, sha256_hex};
use tokonomi_core::trace::{
    TOOL_OUTPUT_INDEX_BYTES, TraceDocKind, blob_key, decode_chunk, extract_trace_docs,
};

use crate::schema::{machines, sessions, trace_chunks, usage_events};
use tokonomi_store::error::StoreError;
use tokonomi_store::unified::TokonomiStore;

use crate::{
    ChunkBlobStore, ChunkUpload, DeletionReport, HubStoreError, HubUsageEvent, IndexReport,
    IngestOutcome, MachineRecord, NewMachine, PutChunkOutcome, SEARCH_LIMIT_CAP, SearchFilter,
    SessionDetailRecord, SessionListFilter, SessionRollup, SessionTranscript, SubagentFilter,
    TraceChunkRecord, TraceDeletion, TraceHit, TranscriptTurn, TranscriptTurnKind,
    UsageQueryFilter,
};

const BUSY_TIMEOUT_MS: u64 = 5_000;

#[derive(Queryable, QueryableByName, Selectable)]
#[diesel(table_name = usage_events)]
#[diesel(check_for_backend(Sqlite))]
struct HubEventRow {
    machine_id: String,
    event_id: String,
    tool: String,
    model: String,
    session_id: String,
    is_subagent: bool,
    subagent_id: Option<String>,
    project: Option<String>,
    parent_session_id: Option<String>,
    timestamp_us: i64,
    day_utc: String,
    input_tokens: i64,
    output_tokens: i64,
    thinking_tokens: i64,
    cache_read_tokens: i64,
    cache_write_5m_tokens: i64,
    cache_write_1h_tokens: i64,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = machines)]
#[diesel(check_for_backend(Sqlite))]
struct MachineRow {
    machine_id: String,
    hostname: String,
    os: Option<String>,
    arch: Option<String>,
    agent_version: Option<String>,
    last_seen_at_us: Option<i64>,
    created_at_us: i64,
    revoked_at_us: Option<i64>,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = sessions)]
#[diesel(check_for_backend(Sqlite))]
struct SessionRow {
    machine_id: String,
    tool: String,
    session_id: String,
    project: Option<String>,
    parent_session_id: Option<String>,
    is_subagent: bool,
    first_event_us: i64,
    last_event_us: i64,
    event_count: i64,
    input_tokens: i64,
    output_tokens: i64,
    thinking_tokens: i64,
    cache_read_tokens: i64,
    cache_write_5m_tokens: i64,
    cache_write_1h_tokens: i64,
}

#[derive(Clone, Queryable, Selectable, Insertable)]
#[diesel(table_name = trace_chunks)]
#[diesel(check_for_backend(Sqlite))]
struct ChunkRow {
    machine_id: String,
    tool: String,
    session_id: String,
    source_hash: String,
    seq: i64,
    sha256: String,
    blob_key: String,
    compressed_bytes: i64,
    parser_version: i64,
    indexed_at_us: Option<i64>,
}

#[derive(QueryableByName)]
struct TextRow {
    #[diesel(sql_type = Text)]
    value: String,
}

#[derive(QueryableByName)]
struct IntRow {
    #[diesel(sql_type = BigInt)]
    value: i64,
}

#[derive(QueryableByName)]
struct HitRow {
    #[diesel(sql_type = Text)]
    machine_id: String,
    #[diesel(sql_type = Text)]
    tool: String,
    #[diesel(sql_type = Text)]
    session_id: String,
    #[diesel(sql_type = Text)]
    source_hash: String,
    #[diesel(sql_type = BigInt)]
    seq: i64,
    #[diesel(sql_type = Text)]
    kind: String,
    #[diesel(sql_type = Nullable<BigInt>)]
    timestamp_us: Option<i64>,
    #[diesel(sql_type = Text)]
    snippet: String,
}

pub struct HubStore {
    conn: Mutex<SqliteConnection>,
}

const USAGE_TABLE: &str = "usage_events";

const EVENT_COLUMNS: &str = "machine_id, event_id, tool, model, session_id, is_subagent, \
    subagent_id, project, parent_session_id, timestamp_us, day_utc, input_tokens, output_tokens, \
    thinking_tokens, cache_read_tokens, cache_write_5m_tokens, cache_write_1h_tokens";

impl fmt::Debug for HubStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HubStore").finish_non_exhaustive()
    }
}

fn to_i64(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

fn to_u64(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

fn parse_tool(s: &str) -> Result<Tool, HubStoreError> {
    Tool::from_str(s).map_err(|e| HubStoreError::Database(e.to_string()))
}

fn event_to_row(machine_id: &str, e: &UsageEvent) -> HubEventRow {
    HubEventRow {
        machine_id: machine_id.to_owned(),
        event_id: e.event_id.clone(),
        tool: e.tool.as_str().to_owned(),
        model: e.model.clone(),
        session_id: e.session_id.clone(),
        is_subagent: e.is_subagent,
        subagent_id: e.subagent_id.clone(),
        project: e.project.clone(),
        parent_session_id: e.parent_session_id.clone(),
        timestamp_us: e.timestamp.as_microsecond(),
        day_utc: e.timestamp.strftime("%Y-%m-%d").to_string(),
        input_tokens: to_i64(e.tokens.input_tokens),
        output_tokens: to_i64(e.tokens.output_tokens),
        thinking_tokens: to_i64(e.tokens.thinking_tokens),
        cache_read_tokens: to_i64(e.tokens.cache_read_tokens),
        cache_write_5m_tokens: to_i64(e.tokens.cache_write_5m_tokens),
        cache_write_1h_tokens: to_i64(e.tokens.cache_write_1h_tokens),
    }
}

fn row_to_hub_event(row: HubEventRow) -> Result<HubUsageEvent, HubStoreError> {
    Ok(HubUsageEvent {
        machine_id: row.machine_id.clone(),
        event: row_to_event(row)?,
    })
}

fn row_to_event(r: HubEventRow) -> Result<UsageEvent, HubStoreError> {
    Ok(UsageEvent {
        tool: parse_tool(&r.tool)?,
        event_id: r.event_id,
        model: r.model,
        session_id: r.session_id,
        is_subagent: r.is_subagent,
        subagent_id: r.subagent_id,
        timestamp: Timestamp::from_microsecond(r.timestamp_us).unwrap_or(Timestamp::UNIX_EPOCH),
        tokens: TokenCounts {
            input_tokens: to_u64(r.input_tokens),
            output_tokens: to_u64(r.output_tokens),
            thinking_tokens: to_u64(r.thinking_tokens),
            cache_read_tokens: to_u64(r.cache_read_tokens),
            cache_write_5m_tokens: to_u64(r.cache_write_5m_tokens),
            cache_write_1h_tokens: to_u64(r.cache_write_1h_tokens),
        },
        project: r.project,
        parent_session_id: r.parent_session_id,
    })
}

fn chunk_to_record(r: ChunkRow) -> Result<TraceChunkRecord, HubStoreError> {
    Ok(TraceChunkRecord {
        tool: parse_tool(&r.tool)?,
        machine_id: r.machine_id,
        session_id: r.session_id,
        source_hash: r.source_hash,
        seq: to_u64(r.seq),
        sha256: r.sha256,
        blob_key: r.blob_key,
        compressed_bytes: to_u64(r.compressed_bytes),
        parser_version: r.parser_version,
        indexed_at_us: r.indexed_at_us,
    })
}

fn session_row_to_rollup(r: SessionRow) -> Result<SessionRollup, HubStoreError> {
    Ok(SessionRollup {
        tool: parse_tool(&r.tool)?,
        machine_id: r.machine_id,
        session_id: r.session_id,
        project: r.project,
        parent_session_id: r.parent_session_id,
        is_subagent: r.is_subagent,
        first_event_us: r.first_event_us,
        last_event_us: r.last_event_us,
        event_count: to_u64(r.event_count),
        tokens: TokenCounts {
            input_tokens: to_u64(r.input_tokens),
            output_tokens: to_u64(r.output_tokens),
            thinking_tokens: to_u64(r.thinking_tokens),
            cache_read_tokens: to_u64(r.cache_read_tokens),
            cache_write_5m_tokens: to_u64(r.cache_write_5m_tokens),
            cache_write_1h_tokens: to_u64(r.cache_write_1h_tokens),
        },
    })
}

fn non_empty_trimmed(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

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

const REFRESH_SESSION_SQL: &str = "
INSERT INTO sessions (machine_id, tool, session_id, project, parent_session_id, is_subagent,
    first_event_us, last_event_us, event_count, input_tokens, output_tokens, thinking_tokens,
    cache_read_tokens, cache_write_5m_tokens, cache_write_1h_tokens)
SELECT e.machine_id, e.tool, e.session_id,
    (SELECT p.project FROM {usage} p
      WHERE p.machine_id = e.machine_id AND p.tool = e.tool AND p.session_id = e.session_id
        AND p.project <> '' ORDER BY p.timestamp_us, p.event_id LIMIT 1),
    (SELECT p.parent_session_id FROM {usage} p
      WHERE p.machine_id = e.machine_id AND p.tool = e.tool AND p.session_id = e.session_id
        AND p.parent_session_id <> '' ORDER BY p.timestamp_us, p.event_id LIMIT 1),
    MAX(e.is_subagent), MIN(e.timestamp_us), MAX(e.timestamp_us), COUNT(*),
    SUM(e.input_tokens), SUM(e.output_tokens), SUM(e.thinking_tokens),
    SUM(e.cache_read_tokens), SUM(e.cache_write_5m_tokens), SUM(e.cache_write_1h_tokens)
FROM {usage} e
WHERE e.machine_id = ?1 AND e.tool = ?2 AND e.session_id = ?3
GROUP BY e.machine_id, e.tool, e.session_id
ON CONFLICT (machine_id, tool, session_id) DO UPDATE SET
    project = excluded.project,
    parent_session_id = excluded.parent_session_id,
    is_subagent = excluded.is_subagent,
    first_event_us = excluded.first_event_us,
    last_event_us = excluded.last_event_us,
    event_count = excluded.event_count,
    input_tokens = excluded.input_tokens,
    output_tokens = excluded.output_tokens,
    thinking_tokens = excluded.thinking_tokens,
    cache_read_tokens = excluded.cache_read_tokens,
    cache_write_5m_tokens = excluded.cache_write_5m_tokens,
    cache_write_1h_tokens = excluded.cache_write_1h_tokens";

const SEARCH_SQL: &str = "
SELECT trace_fts.machine_id AS machine_id, trace_fts.tool AS tool, trace_fts.session_id AS session_id,
    trace_fts.source_hash AS source_hash, trace_fts.seq AS seq, trace_fts.kind AS kind, trace_fts.timestamp_us AS timestamp_us,
    snippet(trace_fts, 0, '', '', '...', 32) AS snippet
FROM trace_fts
LEFT JOIN sessions s
    ON s.machine_id = trace_fts.machine_id AND s.tool = trace_fts.tool AND s.session_id = trace_fts.session_id
WHERE trace_fts MATCH ?1
    AND (?2 IS NULL OR trace_fts.machine_id = ?2)
    AND (?3 IS NULL OR trace_fts.tool = ?3)
    AND (?4 IS NULL OR s.project = ?4)
    AND (?5 IS NULL OR trace_fts.session_id = ?5)
    AND (?6 IS NULL OR trace_fts.timestamp_us >= ?6)
    AND (?7 IS NULL OR trace_fts.timestamp_us <= ?7)
ORDER BY bm25(trace_fts), trace_fts.machine_id, trace_fts.tool, trace_fts.source_hash, trace_fts.seq, trace_fts.doc_ordinal
LIMIT ?8";

fn fts_query(query: &str) -> Option<String> {
    let terms: Vec<String> = query
        .split_whitespace()
        .filter(|t| t.chars().any(char::is_alphanumeric))
        .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

fn kind_str(kind: TraceDocKind) -> Result<String, HubStoreError> {
    match serde_json::to_value(kind) {
        Ok(serde_json::Value::String(s)) => Ok(s),
        other => Err(HubStoreError::Database(format!(
            "unexpected kind encoding {other:?}"
        ))),
    }
}

fn truncate_utf8(s: &str, max: usize) -> &str {
    let end = (0..=max.min(s.len()))
        .rev()
        .find(|&i| s.is_char_boundary(i))
        .unwrap_or(0);
    &s[..end]
}

fn delete_chunk_docs(conn: &mut SqliteConnection, c: &ChunkRow) -> Result<(), HubStoreError> {
    diesel::sql_query(
        "DELETE FROM trace_fts WHERE machine_id = ?1 AND tool = ?2 AND source_hash = ?3 AND seq = ?4",
    )
    .bind::<Text, _>(&c.machine_id)
    .bind::<Text, _>(&c.tool)
    .bind::<Text, _>(&c.source_hash)
    .bind::<BigInt, _>(c.seq)
    .execute(conn)?;
    Ok(())
}

fn load_chunk_text(blobs: &dyn ChunkBlobStore, c: &ChunkRow) -> Result<Vec<u8>, String> {
    let bytes = blobs
        .get(&c.blob_key)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "blob missing from trace archive".to_owned())?;
    if sha256_hex(&bytes) != c.sha256 {
        return Err("blob fails its sha256 check".to_owned());
    }
    decode_chunk(&bytes).map_err(|e| format!("blob fails to decompress: {e}"))
}

fn index_chunk(
    conn: &mut SqliteConnection,
    blobs: &dyn ChunkBlobStore,
    c: &ChunkRow,
    now_us: i64,
) -> Result<Result<(), String>, HubStoreError> {
    let raw = match load_chunk_text(blobs, c) {
        Ok(raw) => raw,
        Err(reason) => {
            return Ok(Err(format!(
                "skipping trace chunk {}: {reason}",
                c.blob_key
            )));
        }
    };
    let docs = extract_trace_docs(parse_tool(&c.tool)?, &raw);
    conn.immediate_transaction(|conn| {
        delete_chunk_docs(conn, c)?;
        for (ordinal, doc) in docs.iter().enumerate() {
            let text = if doc.kind == TraceDocKind::ToolOutput {
                truncate_utf8(&doc.text, TOOL_OUTPUT_INDEX_BYTES)
            } else {
                &doc.text
            };
            diesel::sql_query(
                "INSERT INTO trace_fts (text, machine_id, tool, session_id, source_hash, seq,
                    doc_ordinal, kind, timestamp_us) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )
            .bind::<Text, _>(text)
            .bind::<Text, _>(&c.machine_id)
            .bind::<Text, _>(&c.tool)
            .bind::<Text, _>(&c.session_id)
            .bind::<Text, _>(&c.source_hash)
            .bind::<BigInt, _>(c.seq)
            .bind::<BigInt, _>(i64::try_from(ordinal).unwrap_or(i64::MAX))
            .bind::<Text, _>(kind_str(doc.kind)?)
            .bind::<Nullable<BigInt>, _>(doc.timestamp_us)
            .execute(conn)?;
        }
        diesel::update(trace_chunks::table.find((&c.machine_id, &c.tool, &c.source_hash, c.seq)))
            .set(trace_chunks::indexed_at_us.eq(now_us))
            .execute(conn)?;
        Ok::<_, HubStoreError>(())
    })?;
    Ok(Ok(()))
}

impl HubStore {
    pub fn open(path: &Path) -> Result<Self, HubStoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        TokonomiStore::open(path).map_err(|e| match e {
            StoreError::NewerSchema(v) => HubStoreError::NewerSchema(v),
            other => HubStoreError::Migration(other.to_string()),
        })?;
        let url = path.to_str().ok_or_else(|| {
            HubStoreError::Database(format!("path is not valid UTF-8: {}", path.display()))
        })?;
        let mut conn = SqliteConnection::establish(url)?;
        conn.batch_execute(&format!(
            "PRAGMA busy_timeout = {BUSY_TIMEOUT_MS}; PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;"
        ))?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn data_version(&self) -> Result<i64, HubStoreError> {
        self.pragma_int("SELECT data_version AS value FROM pragma_data_version()")
    }

    fn refresh_session_sql(&self) -> String {
        REFRESH_SESSION_SQL.replace("{usage}", USAGE_TABLE)
    }

    fn load_event(
        &self,
        conn: &mut SqliteConnection,
        machine_id: &str,
        event_id: &str,
    ) -> Result<Option<HubEventRow>, HubStoreError> {
        Ok(diesel::sql_query(format!(
            "SELECT {EVENT_COLUMNS} FROM {} WHERE machine_id = ?1 AND event_id = ?2",
            USAGE_TABLE
        ))
        .bind::<Text, _>(machine_id)
        .bind::<Text, _>(event_id)
        .get_result(conn)
        .optional()?)
    }

    fn upsert_event_row(
        &self,
        conn: &mut SqliteConnection,
        row: &HubEventRow,
    ) -> Result<(), HubStoreError> {
        diesel::sql_query(format!(
            "INSERT INTO {} ({EVENT_COLUMNS})
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
             ON CONFLICT (machine_id, event_id) DO UPDATE SET
                tool = excluded.tool, model = excluded.model, session_id = excluded.session_id,
                is_subagent = excluded.is_subagent, subagent_id = excluded.subagent_id,
                project = excluded.project, parent_session_id = excluded.parent_session_id,
                timestamp_us = excluded.timestamp_us, day_utc = excluded.day_utc,
                input_tokens = excluded.input_tokens, output_tokens = excluded.output_tokens,
                thinking_tokens = excluded.thinking_tokens,
                cache_read_tokens = excluded.cache_read_tokens,
                cache_write_5m_tokens = excluded.cache_write_5m_tokens,
                cache_write_1h_tokens = excluded.cache_write_1h_tokens",
            USAGE_TABLE
        ))
        .bind::<Text, _>(&row.machine_id)
        .bind::<Text, _>(&row.event_id)
        .bind::<Text, _>(&row.tool)
        .bind::<Text, _>(&row.model)
        .bind::<Text, _>(&row.session_id)
        .bind::<Bool, _>(row.is_subagent)
        .bind::<Nullable<Text>, _>(&row.subagent_id)
        .bind::<Nullable<Text>, _>(&row.project)
        .bind::<Nullable<Text>, _>(&row.parent_session_id)
        .bind::<BigInt, _>(row.timestamp_us)
        .bind::<Text, _>(&row.day_utc)
        .bind::<BigInt, _>(row.input_tokens)
        .bind::<BigInt, _>(row.output_tokens)
        .bind::<BigInt, _>(row.thinking_tokens)
        .bind::<BigInt, _>(row.cache_read_tokens)
        .bind::<BigInt, _>(row.cache_write_5m_tokens)
        .bind::<BigInt, _>(row.cache_write_1h_tokens)
        .execute(conn)?;
        Ok(())
    }

    pub fn connection(&self) -> Result<MutexGuard<'_, SqliteConnection>, HubStoreError> {
        self.conn()
    }

    fn conn(&self) -> Result<MutexGuard<'_, SqliteConnection>, HubStoreError> {
        self.conn
            .lock()
            .map_err(|_| HubStoreError::Database("hub store connection lock poisoned".to_owned()))
    }

    fn pragma_text(&self, sql: &str) -> Result<String, HubStoreError> {
        let row: TextRow = diesel::sql_query(sql).get_result(&mut *self.conn()?)?;
        Ok(row.value)
    }

    fn pragma_int(&self, sql: &str) -> Result<i64, HubStoreError> {
        let row: IntRow = diesel::sql_query(sql).get_result(&mut *self.conn()?)?;
        Ok(row.value)
    }

    pub fn journal_mode(&self) -> Result<String, HubStoreError> {
        self.pragma_text("SELECT journal_mode AS value FROM pragma_journal_mode()")
    }

    pub fn busy_timeout_ms(&self) -> Result<i64, HubStoreError> {
        self.pragma_int("SELECT timeout AS value FROM pragma_busy_timeout()")
    }

    pub fn synchronous_mode(&self) -> Result<i64, HubStoreError> {
        self.pragma_int("SELECT synchronous AS value FROM pragma_synchronous()")
    }

    pub fn table_names(&self) -> Result<Vec<String>, HubStoreError> {
        let rows: Vec<TextRow> = diesel::sql_query(
            "SELECT name AS value FROM sqlite_master WHERE type = 'table' ORDER BY name",
        )
        .load(&mut *self.conn()?)?;
        Ok(rows.into_iter().map(|r| r.value).collect())
    }

    pub fn create_machine(&self, machine: &NewMachine) -> Result<(), HubStoreError> {
        diesel::insert_into(machines::table)
            .values((
                machines::machine_id.eq(&machine.machine_id),
                machines::hostname.eq(&machine.hostname),
                machines::secret_hash.eq(&machine.secret_hash),
                machines::created_at_us.eq(machine.created_at_us),
            ))
            .execute(&mut *self.conn()?)?;
        Ok(())
    }

    pub fn ingest_events(
        &self,
        machine_id: &str,
        events: &[UsageEvent],
    ) -> Result<IngestOutcome, HubStoreError> {
        let refresh_sql = self.refresh_session_sql();
        self.conn()?.immediate_transaction(|conn| {
            let mut outcome = IngestOutcome::default();
            let mut touched = BTreeSet::new();
            for event in events {
                let existing = self.load_event(conn, machine_id, &event.event_id)?;
                let merged = match existing {
                    Some(row) => {
                        touched.insert((row.tool.clone(), row.session_id.clone()));
                        merge_events(&row_to_event(row)?, event)
                    }
                    None => {
                        outcome.inserted += 1;
                        event.clone()
                    }
                };
                touched.insert((merged.tool.as_str().to_owned(), merged.session_id.clone()));
                self.upsert_event_row(conn, &event_to_row(machine_id, &merged))?;
            }
            for (tool, session_id) in &touched {
                diesel::sql_query(&refresh_sql)
                    .bind::<Text, _>(machine_id)
                    .bind::<Text, _>(tool)
                    .bind::<Text, _>(session_id)
                    .execute(conn)?;
            }
            Ok(outcome)
        })
    }

    pub fn list_usage_events(&self, machine_id: &str) -> Result<Vec<UsageEvent>, HubStoreError> {
        let rows: Vec<HubEventRow> = diesel::sql_query(format!(
            "SELECT {EVENT_COLUMNS} FROM {} WHERE machine_id = ?1 ORDER BY timestamp_us, event_id",
            USAGE_TABLE
        ))
        .bind::<Text, _>(machine_id)
        .load(&mut *self.conn()?)?;
        rows.into_iter().map(row_to_event).collect()
    }

    pub fn list_sessions(
        &self,
        machine_id: Option<&str>,
    ) -> Result<Vec<SessionRollup>, HubStoreError> {
        let mut query = sessions::table
            .order((
                sessions::machine_id.asc(),
                sessions::tool.asc(),
                sessions::session_id.asc(),
            ))
            .select(SessionRow::as_select())
            .into_boxed();
        if let Some(m) = machine_id {
            query = query.filter(sessions::machine_id.eq(m.to_owned()));
        }
        query
            .load(&mut *self.conn()?)?
            .into_iter()
            .map(session_row_to_rollup)
            .collect()
    }

    pub fn put_trace_chunk(
        &self,
        blobs: &dyn ChunkBlobStore,
        upload: &ChunkUpload,
    ) -> Result<PutChunkOutcome, HubStoreError> {
        if sha256_hex(&upload.compressed) != upload.sha256 {
            return Ok(PutChunkOutcome::ChecksumMismatch);
        }
        let tool = upload.tool.as_str();
        let seq = to_i64(upload.seq);
        let mut conn = self.conn()?;
        let existing: Option<String> = trace_chunks::table
            .find((&upload.machine_id, tool, &upload.source_hash, seq))
            .select(trace_chunks::sha256)
            .first(&mut *conn)
            .optional()?;
        if let Some(sha) = existing {
            return Ok(if sha == upload.sha256 {
                PutChunkOutcome::AlreadyStored
            } else {
                PutChunkOutcome::Conflict
            });
        }
        let key = blob_key(
            &upload.machine_id,
            upload.tool,
            &upload.source_hash,
            upload.seq,
        );
        match blobs.put(&key, &upload.compressed) {
            Err(crate::BlobError::AlreadyExists(_)) => return Ok(PutChunkOutcome::Conflict),
            other => other?,
        }
        diesel::insert_into(trace_chunks::table)
            .values(&ChunkRow {
                machine_id: upload.machine_id.clone(),
                tool: tool.to_owned(),
                session_id: upload.session_id.clone(),
                source_hash: upload.source_hash.clone(),
                seq,
                sha256: upload.sha256.clone(),
                blob_key: key,
                compressed_bytes: i64::try_from(upload.compressed.len()).unwrap_or(i64::MAX),
                parser_version: upload.parser_version,
                indexed_at_us: None,
            })
            .execute(&mut *conn)?;
        Ok(PutChunkOutcome::Stored)
    }

    fn load_chunks(
        conn: &mut SqliteConnection,
        machine_id: Option<&str>,
        only_unindexed: bool,
    ) -> Result<Vec<ChunkRow>, HubStoreError> {
        use trace_chunks::dsl as tc;

        let mut query = tc::trace_chunks
            .order((
                tc::machine_id.asc(),
                tc::tool.asc(),
                tc::source_hash.asc(),
                tc::seq.asc(),
            ))
            .select(ChunkRow::as_select())
            .into_boxed();
        if let Some(m) = machine_id {
            query = query.filter(tc::machine_id.eq(m.to_owned()));
        }
        if only_unindexed {
            query = query.filter(tc::indexed_at_us.is_null());
        }
        Ok(query.load(conn)?)
    }

    pub fn list_trace_chunks(
        &self,
        machine_id: Option<&str>,
    ) -> Result<Vec<TraceChunkRecord>, HubStoreError> {
        Self::load_chunks(&mut *self.conn()?, machine_id, false)?
            .into_iter()
            .map(chunk_to_record)
            .collect()
    }

    fn index_chunks(
        conn: &mut SqliteConnection,
        blobs: &dyn ChunkBlobStore,
        chunks: &[ChunkRow],
        now_us: i64,
    ) -> Result<IndexReport, HubStoreError> {
        let mut report = IndexReport::default();
        for chunk in chunks {
            match index_chunk(conn, blobs, chunk, now_us)? {
                Ok(()) => report.indexed += 1,
                Err(warning) => {
                    report.skipped += 1;
                    report.warnings.push(warning);
                }
            }
        }
        Ok(report)
    }

    pub fn index_pending(
        &self,
        blobs: &dyn ChunkBlobStore,
        now_us: i64,
    ) -> Result<IndexReport, HubStoreError> {
        let mut conn = self.conn()?;
        let pending = Self::load_chunks(&mut conn, None, true)?;
        Self::index_chunks(&mut conn, blobs, &pending, now_us)
    }

    pub fn reindex(
        &self,
        blobs: &dyn ChunkBlobStore,
        now_us: i64,
    ) -> Result<IndexReport, HubStoreError> {
        let mut conn = self.conn()?;
        conn.immediate_transaction(|conn| {
            diesel::sql_query("DELETE FROM trace_fts").execute(conn)?;
            diesel::update(trace_chunks::table)
                .set(trace_chunks::indexed_at_us.eq(None::<i64>))
                .execute(conn)?;
            Ok::<_, HubStoreError>(())
        })?;
        let all = Self::load_chunks(&mut conn, None, false)?;
        Self::index_chunks(&mut conn, blobs, &all, now_us)
    }

    pub fn search_traces(
        &self,
        query: &str,
        filter: &SearchFilter,
        limit: usize,
    ) -> Result<Vec<TraceHit>, HubStoreError> {
        let Some(fts) = fts_query(query) else {
            return Ok(Vec::new());
        };
        let limit = i64::try_from(limit.min(SEARCH_LIMIT_CAP)).unwrap_or(0);
        let rows: Vec<HitRow> = diesel::sql_query(SEARCH_SQL)
            .bind::<Text, _>(fts)
            .bind::<Nullable<Text>, _>(filter.machine_id.as_deref())
            .bind::<Nullable<Text>, _>(filter.tool.map(|t| t.as_str()))
            .bind::<Nullable<Text>, _>(filter.project.as_deref())
            .bind::<Nullable<Text>, _>(filter.session_id.as_deref())
            .bind::<Nullable<BigInt>, _>(filter.since_us)
            .bind::<Nullable<BigInt>, _>(filter.until_us)
            .bind::<BigInt, _>(limit)
            .load(&mut *self.conn()?)?;
        rows.into_iter()
            .map(|r| {
                Ok(TraceHit {
                    tool: parse_tool(&r.tool)?,
                    kind: serde_json::from_value(serde_json::Value::String(r.kind))
                        .map_err(|e| HubStoreError::Database(e.to_string()))?,
                    machine_id: r.machine_id,
                    session_id: r.session_id,
                    source_hash: r.source_hash,
                    seq: to_u64(r.seq),
                    timestamp_us: r.timestamp_us,
                    snippet: r.snippet,
                })
            })
            .collect()
    }

    fn target_chunks(
        conn: &mut SqliteConnection,
        target: &TraceDeletion,
    ) -> Result<Vec<ChunkRow>, HubStoreError> {
        use sessions::dsl as se;
        use trace_chunks::dsl as tc;

        let mut direct_chunks: Vec<ChunkRow> = Vec::new();
        let roots: Vec<(String, String, String)> = match target {
            TraceDeletion::Machine { machine_id } => {
                return Self::load_chunks(conn, Some(machine_id), false);
            }
            TraceDeletion::Session {
                machine_id,
                tool,
                session_id,
            } => vec![(
                machine_id.clone(),
                tool.as_str().to_owned(),
                session_id.clone(),
            )],
            TraceDeletion::SessionAnyTool {
                machine_id,
                session_id,
            } => {
                let mut found: BTreeSet<(String, String, String)> = se::sessions
                    .filter(se::machine_id.eq(machine_id))
                    .filter(se::session_id.eq(session_id))
                    .select((se::machine_id, se::tool, se::session_id))
                    .load(conn)?
                    .into_iter()
                    .collect();
                let from_chunks: Vec<(String, String, String)> = tc::trace_chunks
                    .filter(tc::machine_id.eq(machine_id))
                    .filter(tc::session_id.eq(session_id))
                    .select((tc::machine_id, tc::tool, tc::session_id))
                    .distinct()
                    .load(conn)?;
                found.extend(from_chunks);
                found.into_iter().collect()
            }
            TraceDeletion::Project { project } => se::sessions
                .filter(se::project.eq(project))
                .select((se::machine_id, se::tool, se::session_id))
                .load(conn)?,
            TraceDeletion::OlderThan { before_us } => {
                let old_sessions: Vec<(String, String, String)> = se::sessions
                    .filter(se::last_event_us.lt(*before_us))
                    .select((se::machine_id, se::tool, se::session_id))
                    .load(conn)?;
                let all_session_keys: BTreeSet<(String, String, String)> = se::sessions
                    .select((se::machine_id, se::tool, se::session_id))
                    .load(conn)?
                    .into_iter()
                    .collect();
                let indexed_old: Vec<ChunkRow> = tc::trace_chunks
                    .filter(tc::indexed_at_us.lt(*before_us))
                    .select(ChunkRow::as_select())
                    .load(conn)?;
                for chunk in indexed_old {
                    let key = (
                        chunk.machine_id.clone(),
                        chunk.tool.clone(),
                        chunk.session_id.clone(),
                    );
                    if !all_session_keys.contains(&key) {
                        direct_chunks.push(chunk);
                    }
                }
                old_sessions
            }
        };

        let mut targets: BTreeSet<(String, String, String)> = BTreeSet::new();
        let mut queue: VecDeque<(String, String, String)> = VecDeque::new();
        for root in roots {
            if targets.insert(root.clone()) {
                queue.push_back(root);
            }
        }
        while let Some((machine_id, tool, session_id)) = queue.pop_front() {
            let children: Vec<String> = se::sessions
                .filter(se::machine_id.eq(&machine_id))
                .filter(se::tool.eq(&tool))
                .filter(se::parent_session_id.eq(&session_id))
                .select(se::session_id)
                .load(conn)?;
            for child in children {
                let key = (machine_id.clone(), tool.clone(), child);
                if targets.insert(key.clone()) {
                    queue.push_back(key);
                }
            }
        }

        let mut seen_chunks: BTreeSet<(String, String, String, i64)> = BTreeSet::new();
        let mut chunks = Vec::new();
        for chunk in direct_chunks {
            let k = (
                chunk.machine_id.clone(),
                chunk.tool.clone(),
                chunk.source_hash.clone(),
                chunk.seq,
            );
            if seen_chunks.insert(k) {
                chunks.push(chunk);
            }
        }
        for (machine_id, tool, session_id) in &targets {
            let matched = tc::trace_chunks
                .filter(tc::machine_id.eq(machine_id))
                .filter(tc::tool.eq(tool))
                .filter(tc::session_id.eq(session_id))
                .select(ChunkRow::as_select())
                .load(conn)?;
            for chunk in matched {
                let k = (
                    chunk.machine_id.clone(),
                    chunk.tool.clone(),
                    chunk.source_hash.clone(),
                    chunk.seq,
                );
                if seen_chunks.insert(k) {
                    chunks.push(chunk);
                }
            }
        }
        Ok(chunks)
    }

    pub fn delete_traces(
        &self,
        blobs: &dyn ChunkBlobStore,
        target: &TraceDeletion,
    ) -> Result<DeletionReport, HubStoreError> {
        let mut conn = self.conn()?;
        let chunks = Self::target_chunks(&mut conn, target)?;
        let mut report = DeletionReport::default();
        let mut sessions_deleted: BTreeSet<(String, String, String)> = BTreeSet::new();
        for c in &chunks {
            blobs.delete(&c.blob_key)?;
            conn.immediate_transaction(|conn| {
                delete_chunk_docs(conn, c)?;
                diesel::delete(trace_chunks::table.find((
                    &c.machine_id,
                    &c.tool,
                    &c.source_hash,
                    c.seq,
                )))
                .execute(conn)?;
                Ok::<_, HubStoreError>(())
            })?;
            report.chunks_deleted += 1;
            sessions_deleted.insert((c.machine_id.clone(), c.tool.clone(), c.session_id.clone()));
        }
        report.sessions_deleted = u64::try_from(sessions_deleted.len()).unwrap_or(u64::MAX);
        Ok(report)
    }

    pub fn record_machine_seen(
        &self,
        machine_id: &str,
        now_us: i64,
        os: Option<&str>,
        arch: Option<&str>,
        agent_version: Option<&str>,
    ) -> Result<(), HubStoreError> {
        Self::record_machine_seen_on(
            &mut *self.conn()?,
            machine_id,
            now_us,
            os,
            arch,
            agent_version,
        )?;
        Ok(())
    }

    pub fn record_machine_seen_on(
        conn: &mut SqliteConnection,
        machine_id: &str,
        now_us: i64,
        os: Option<&str>,
        arch: Option<&str>,
        agent_version: Option<&str>,
    ) -> QueryResult<()> {
        diesel::sql_query(
            "UPDATE machines
             SET last_seen_at_us = ?1,
                 os = COALESCE(?2, os),
                 arch = COALESCE(?3, arch),
                 agent_version = COALESCE(?4, agent_version)
             WHERE machine_id = ?5",
        )
        .bind::<BigInt, _>(now_us)
        .bind::<Nullable<Text>, _>(non_empty_trimmed(os))
        .bind::<Nullable<Text>, _>(non_empty_trimmed(arch))
        .bind::<Nullable<Text>, _>(non_empty_trimmed(agent_version))
        .bind::<Text, _>(machine_id)
        .execute(conn)?;
        Ok(())
    }

    pub fn list_machine_records(&self) -> Result<Vec<MachineRecord>, HubStoreError> {
        let rows: Vec<MachineRow> = machines::table
            .order((machines::created_at_us.asc(), machines::machine_id.asc()))
            .select(MachineRow::as_select())
            .load(&mut *self.conn()?)?;
        Ok(rows
            .into_iter()
            .map(|r| MachineRecord {
                machine_id: r.machine_id,
                hostname: r.hostname,
                os: r.os,
                arch: r.arch,
                agent_version: r.agent_version,
                last_seen_at_us: r.last_seen_at_us,
                created_at_us: r.created_at_us,
                revoked_at_us: r.revoked_at_us,
            })
            .collect())
    }

    pub fn query_usage_events(
        &self,
        filter: &UsageQueryFilter,
    ) -> Result<Vec<HubUsageEvent>, HubStoreError> {
        let subagent = match filter.subagents {
            SubagentFilter::All => None,
            SubagentFilter::Only => Some(true),
            SubagentFilter::Exclude => Some(false),
        };
        let rows: Vec<HubEventRow> = diesel::sql_query(format!(
            "SELECT {EVENT_COLUMNS} FROM {}
             WHERE (?1 IS NULL OR timestamp_us >= ?1) AND (?2 IS NULL OR timestamp_us <= ?2)
                AND (?3 IS NULL OR tool = ?3) AND (?4 IS NULL OR machine_id = ?4)
                AND (?5 IS NULL OR is_subagent = ?5)
             ORDER BY timestamp_us, machine_id, event_id",
            USAGE_TABLE
        ))
        .bind::<Nullable<BigInt>, _>(filter.since_us)
        .bind::<Nullable<BigInt>, _>(filter.until_us)
        .bind::<Nullable<Text>, _>(filter.tool.map(|t| t.as_str()))
        .bind::<Nullable<Text>, _>(filter.machine_id.as_deref())
        .bind::<Nullable<Bool>, _>(subagent)
        .load(&mut *self.conn()?)?;
        rows.into_iter().map(row_to_hub_event).collect()
    }

    pub fn usage_events_for_sessions(
        &self,
        sessions: &[SessionRollup],
    ) -> Result<Vec<HubUsageEvent>, HubStoreError> {
        if sessions.is_empty() {
            return Ok(Vec::new());
        }
        let keys: Vec<_> = sessions
            .iter()
            .map(|s| (&s.machine_id, s.tool.as_str(), &s.session_id))
            .collect();
        let keys =
            serde_json::to_string(&keys).map_err(|e| HubStoreError::Database(e.to_string()))?;
        let rows = diesel::sql_query(format!(
            "SELECT {EVENT_COLUMNS} FROM {USAGE_TABLE}
             WHERE (machine_id, tool, session_id) IN (
                 SELECT json_extract(value, '$[0]'), json_extract(value, '$[1]'), json_extract(value, '$[2]')
                 FROM json_each(?1)
             )"
        ))
        .bind::<Text, _>(keys)
        .load::<HubEventRow>(&mut *self.conn()?)?;
        rows.into_iter().map(row_to_hub_event).collect()
    }

    pub fn list_sessions_filtered(
        &self,
        filter: &SessionListFilter,
    ) -> Result<Vec<SessionRollup>, HubStoreError> {
        use sessions::dsl as se;

        let mut query = se::sessions
            .order((
                se::last_event_us.desc(),
                se::machine_id.asc(),
                se::tool.asc(),
                se::session_id.asc(),
            ))
            .select(SessionRow::as_select())
            .into_boxed();
        if let Some(tool) = filter.tool {
            query = query.filter(se::tool.eq(tool.as_str().to_owned()));
        }
        if let Some(ref machine_id) = filter.machine_id {
            query = query.filter(se::machine_id.eq(machine_id.clone()));
        }
        let needle = filter
            .q
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        let mut results = Vec::new();
        for row in query.load(&mut *self.conn()?)? {
            let rollup = session_row_to_rollup(row)?;
            if let Some(ref q) = needle {
                let id_match = rollup.session_id.to_ascii_lowercase().contains(q);
                let proj_match = rollup
                    .project
                    .as_deref()
                    .is_some_and(|p| p.to_ascii_lowercase().contains(q));
                if !id_match && !proj_match {
                    continue;
                }
            }
            results.push(rollup);
        }
        Ok(results)
    }

    pub fn sessions_with_traces(&self) -> Result<BTreeSet<(String, Tool, String)>, HubStoreError> {
        use trace_chunks::dsl as tc;

        let rows: Vec<(String, String, String)> = tc::trace_chunks
            .select((tc::machine_id, tc::tool, tc::session_id))
            .distinct()
            .load(&mut *self.conn()?)?;
        let mut out = BTreeSet::new();
        for (machine_id, tool_str, session_id) in rows {
            out.insert((machine_id, parse_tool(&tool_str)?, session_id));
        }
        Ok(out)
    }

    pub fn get_session_detail(
        &self,
        machine_id: &str,
        session_id: &str,
        tool: Option<Tool>,
    ) -> Result<Option<SessionDetailRecord>, HubStoreError> {
        use sessions::dsl as se;
        use trace_chunks::dsl as tc;

        let mut conn = self.conn()?;
        let mut root_query = se::sessions
            .filter(se::machine_id.eq(machine_id))
            .filter(se::session_id.eq(session_id))
            .order((se::last_event_us.desc(), se::tool.asc()))
            .select(SessionRow::as_select())
            .into_boxed();
        if let Some(t) = tool {
            root_query = root_query.filter(se::tool.eq(t.as_str().to_owned()));
        }
        let Some(root_row) = root_query.first(&mut *conn).optional()? else {
            return Ok(None);
        };
        let tool_str = root_row.tool.clone();
        let root = session_row_to_rollup(root_row)?;

        let mut visited: BTreeSet<String> = BTreeSet::new();
        let mut queue: VecDeque<String> = VecDeque::new();
        visited.insert(root.session_id.clone());
        queue.push_back(root.session_id.clone());

        let mut descendants = Vec::new();
        while let Some(parent_id) = queue.pop_front() {
            let children: Vec<SessionRow> = se::sessions
                .filter(se::machine_id.eq(machine_id))
                .filter(se::tool.eq(&tool_str))
                .filter(se::parent_session_id.eq(&parent_id))
                .order((se::first_event_us.asc(), se::session_id.asc()))
                .select(SessionRow::as_select())
                .load(&mut *conn)?;
            for child_row in children {
                if visited.insert(child_row.session_id.clone()) {
                    queue.push_back(child_row.session_id.clone());
                    descendants.push(session_row_to_rollup(child_row)?);
                }
            }
        }
        descendants.sort_by(|a, b| {
            a.first_event_us
                .cmp(&b.first_event_us)
                .then_with(|| a.session_id.cmp(&b.session_id))
        });

        let session_ids: Vec<String> = visited.into_iter().collect();
        let session_ids_json = serde_json::to_string(&session_ids)
            .map_err(|e| HubStoreError::Database(e.to_string()))?;
        let step_rows: Vec<HubEventRow> = diesel::sql_query(format!(
            "SELECT {EVENT_COLUMNS} FROM {}
             WHERE machine_id = ?1 AND tool = ?2
                AND session_id IN (SELECT value FROM json_each(?3))
             ORDER BY timestamp_us, event_id",
            USAGE_TABLE
        ))
        .bind::<Text, _>(machine_id)
        .bind::<Text, _>(&tool_str)
        .bind::<Text, _>(&session_ids_json)
        .load(&mut *conn)?;
        let steps: Vec<UsageEvent> = step_rows
            .into_iter()
            .map(row_to_event)
            .collect::<Result<Vec<_>, _>>()?;

        let trace_count: i64 = tc::trace_chunks
            .filter(tc::machine_id.eq(machine_id))
            .filter(tc::tool.eq(&tool_str))
            .filter(tc::session_id.eq(&root.session_id))
            .count()
            .get_result(&mut *conn)?;

        Ok(Some(SessionDetailRecord {
            session: root,
            descendants,
            steps,
            has_traces: trace_count > 0,
        }))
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

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn session_events_match_the_full_session_key() -> TestResult {
        let dir = tempfile::TempDir::new()?;
        let hub = HubStore::open(&dir.path().join("tokonomi.sqlite"))?;
        let event = |id: &str, tool, session: &str| UsageEvent {
            event_id: id.to_owned(),
            tool,
            session_id: session.to_owned(),
            model: "model".to_owned(),
            timestamp: Timestamp::UNIX_EPOCH,
            tokens: TokenCounts::default(),
            is_subagent: false,
            subagent_id: None,
            project: None,
            parent_session_id: None,
        };
        for (id, hash) in [("a", 1), ("b", 2)] {
            hub.create_machine(&NewMachine {
                machine_id: id.to_owned(),
                hostname: id.to_owned(),
                secret_hash: vec![hash; 32],
                created_at_us: 0,
            })?;
            hub.ingest_events(
                id,
                &[
                    event("first", Tool::Codex, "shared"),
                    event("second", Tool::Codex, "shared"),
                    event("other-tool", Tool::Antigravity, "shared"),
                    event("other-session", Tool::Codex, "other"),
                ],
            )?;
        }
        let sessions = hub.list_sessions_filtered(&SessionListFilter {
            machine_id: Some("a".into()),
            tool: Some(Tool::Codex),
            q: Some("SHARED".into()),
        })?;
        let rows = hub.usage_events_for_sessions(&sessions)?;
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r.machine_id == "a"
            && r.event.tool == Tool::Codex
            && r.event.session_id == "shared"));
        assert!(hub.usage_events_for_sessions(&[])?.is_empty());
        Ok(())
    }

    #[test]
    fn debug_hides_connection() -> TestResult {
        let dir = tempfile::TempDir::new()?;
        let hub = HubStore::open(&dir.path().join("tokonomi.sqlite"))?;
        assert_eq!(format!("{hub:?}"), "HubStore { .. }");
        Ok(())
    }

    #[test]
    fn reopening_creates_parent_dirs_and_keeps_known_migrations() -> TestResult {
        let dir = tempfile::TempDir::new()?;
        let db = dir.path().join("nested/hub/tokonomi.sqlite");
        drop(HubStore::open(&db)?);
        let hub = HubStore::open(&db)?;
        hub.conn()?.batch_execute("PRAGMA synchronous = FULL;")?;
        assert_eq!(hub.synchronous_mode()?, 2);
        Ok(())
    }

    #[test]
    fn truncation_never_splits_a_utf8_character() {
        let text = format!("{}é tail", "a".repeat(TOOL_OUTPUT_INDEX_BYTES - 1));
        assert_eq!(
            truncate_utf8(&text, TOOL_OUTPUT_INDEX_BYTES).len(),
            TOOL_OUTPUT_INDEX_BYTES - 1
        );
        assert_eq!(truncate_utf8("short", TOOL_OUTPUT_INDEX_BYTES), "short");
    }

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
