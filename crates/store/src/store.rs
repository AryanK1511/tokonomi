use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use chrono::{DateTime, Utc};
use rusqlite::types::Value as SqlValue;
use rusqlite::{
    Connection, OptionalExtension, Transaction, TransactionBehavior, params, params_from_iter,
};
use serde::{Deserialize, Serialize};
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent, merge_events};

use crate::error::StoreError;

const BUSY_TIMEOUT_MS: u64 = 5_000;

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct SourceCursor {
    pub source_path: String,
    pub file_id: Option<String>,
    pub byte_offset: u64,
    pub last_row_idx: Option<i64>,
    pub checkpoint_json: Option<String>,
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub enum SubagentFilter {
    #[default]
    All,
    OnlySubagents,
    ExcludeSubagents,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct QueryFilter {
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
    pub tool: Option<Tool>,
    pub model: Option<String>,
    pub subagents: SubagentFilter,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GroupedUsage {
    pub tool: Tool,
    pub model: String,
    pub is_subagent: bool,
    pub tokens: TokenCounts,
    pub event_count: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DailyUsage {
    pub day_utc: String,
    pub tool: Tool,
    pub model: String,
    pub is_subagent: bool,
    pub tokens: TokenCounts,
    pub event_count: u64,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct UpsertOutcome {
    pub inserted: bool,
    pub tokens_increased: bool,
}

#[derive(Debug)]
pub struct LocalStore {
    conn: Connection,
}

fn u64_to_i64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn i64_to_u64(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

fn timestamp_parts(ts: DateTime<Utc>) -> (i64, i64, String) {
    let secs = ts.timestamp();
    let nanos = i64::from(ts.timestamp_subsec_nanos());
    let day_utc = ts.format("%Y-%m-%d").to_string();
    (secs, nanos, day_utc)
}

fn timestamp_from_parts(secs: i64, nanos: i64) -> DateTime<Utc> {
    let nanos_u32 = u32::try_from(nanos).unwrap_or(0);
    DateTime::from_timestamp(secs, nanos_u32).unwrap_or(DateTime::UNIX_EPOCH)
}

fn row_to_event(row: &rusqlite::Row<'_>) -> rusqlite::Result<UsageEvent> {
    let event_id: String = row.get(0)?;
    let tool_str: String = row.get(1)?;
    let tool = Tool::from_str(&tool_str).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, Box::new(err))
    })?;
    let model: String = row.get(2)?;
    let session_id: String = row.get(3)?;
    let is_subagent_i: i64 = row.get(4)?;
    let subagent_id: Option<String> = row.get(5)?;
    let ts_secs: i64 = row.get(6)?;
    let ts_nanos: i64 = row.get(7)?;
    let tokens = TokenCounts {
        input_tokens: i64_to_u64(row.get(8)?),
        output_tokens: i64_to_u64(row.get(9)?),
        thinking_tokens: i64_to_u64(row.get(10)?),
        cache_read_tokens: i64_to_u64(row.get(11)?),
        cache_write_5m_tokens: i64_to_u64(row.get(12)?),
        cache_write_1h_tokens: i64_to_u64(row.get(13)?),
    };
    Ok(UsageEvent {
        event_id,
        tool,
        model,
        session_id,
        is_subagent: is_subagent_i != 0,
        subagent_id,
        timestamp: timestamp_from_parts(ts_secs, ts_nanos),
        tokens,
    })
}

fn build_filter_clause(filter: &QueryFilter) -> (String, Vec<SqlValue>) {
    let mut clauses: Vec<&'static str> = Vec::new();
    let mut values: Vec<SqlValue> = Vec::new();

    if let Some(since) = filter.since {
        let (secs, nanos, _) = timestamp_parts(since);
        clauses.push("(timestamp_secs > ? OR (timestamp_secs = ? AND timestamp_nanos >= ?))");
        values.push(SqlValue::Integer(secs));
        values.push(SqlValue::Integer(secs));
        values.push(SqlValue::Integer(nanos));
    }
    if let Some(until) = filter.until {
        let (secs, nanos, _) = timestamp_parts(until);
        clauses.push("(timestamp_secs < ? OR (timestamp_secs = ? AND timestamp_nanos <= ?))");
        values.push(SqlValue::Integer(secs));
        values.push(SqlValue::Integer(secs));
        values.push(SqlValue::Integer(nanos));
    }
    if let Some(tool) = filter.tool {
        clauses.push("tool = ?");
        values.push(SqlValue::Text(tool.as_str().to_owned()));
    }
    if let Some(ref model) = filter.model {
        clauses.push("model = ?");
        values.push(SqlValue::Text(model.clone()));
    }
    match filter.subagents {
        SubagentFilter::All => {}
        SubagentFilter::OnlySubagents => clauses.push("is_subagent = 1"),
        SubagentFilter::ExcludeSubagents => clauses.push("is_subagent = 0"),
    }

    if clauses.is_empty() {
        (String::new(), values)
    } else {
        (format!(" WHERE {}", clauses.join(" AND ")), values)
    }
}

impl LocalStore {
    fn init_connection(conn: Connection, enable_wal: bool) -> Result<Self, StoreError> {
        conn.busy_timeout(Duration::from_millis(BUSY_TIMEOUT_MS))?;
        if enable_wal {
            let _: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
        }
        conn.execute_batch(
            "PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS usage_events (
                 event_id TEXT PRIMARY KEY,
                 tool TEXT NOT NULL,
                 model TEXT NOT NULL,
                 session_id TEXT NOT NULL,
                 is_subagent INTEGER NOT NULL,
                 subagent_id TEXT,
                 timestamp_secs INTEGER NOT NULL,
                 timestamp_nanos INTEGER NOT NULL,
                 day_utc TEXT NOT NULL,
                 input_tokens INTEGER NOT NULL,
                 output_tokens INTEGER NOT NULL,
                 thinking_tokens INTEGER NOT NULL,
                 cache_read_tokens INTEGER NOT NULL,
                 cache_write_5m_tokens INTEGER NOT NULL,
                 cache_write_1h_tokens INTEGER NOT NULL,
                 synced_at INTEGER
             );
             CREATE INDEX IF NOT EXISTS idx_usage_events_unsent
                 ON usage_events (timestamp_secs, timestamp_nanos, event_id)
                 WHERE synced_at IS NULL;
             CREATE INDEX IF NOT EXISTS idx_usage_events_time_dims
                 ON usage_events (timestamp_secs, timestamp_nanos, tool, model, is_subagent);
             CREATE TABLE IF NOT EXISTS source_cursors (
                 source_path TEXT PRIMARY KEY,
                 file_id TEXT,
                 byte_offset INTEGER NOT NULL,
                 last_row_idx INTEGER,
                 checkpoint_json TEXT
             );",
        )?;
        Ok(Self { conn })
    }

    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(path)?;
        Self::init_connection(conn, true)
    }

    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        Self::init_connection(conn, false)
    }

    pub fn journal_mode(&self) -> Result<String, StoreError> {
        let mode: String = self
            .conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
        Ok(mode)
    }

    pub fn busy_timeout_ms(&self) -> Result<i64, StoreError> {
        let timeout: i64 = self
            .conn
            .query_row("PRAGMA busy_timeout", [], |r| r.get(0))?;
        Ok(timeout)
    }

    pub fn synchronous_mode(&self) -> Result<i64, StoreError> {
        let mode: i64 = self
            .conn
            .query_row("PRAGMA synchronous", [], |r| r.get(0))?;
        Ok(mode)
    }

    fn upsert_event_in_tx(
        tx: &Transaction<'_>,
        event: &UsageEvent,
    ) -> Result<UpsertOutcome, StoreError> {
        let existing: Option<UsageEvent> = tx
            .query_row(
                "SELECT event_id, tool, model, session_id, is_subagent, subagent_id,
                        timestamp_secs, timestamp_nanos,
                        input_tokens, output_tokens, thinking_tokens,
                        cache_read_tokens, cache_write_5m_tokens, cache_write_1h_tokens
                 FROM usage_events
                 WHERE event_id = ?1",
                params![event.event_id],
                row_to_event,
            )
            .optional()?;

        match existing {
            None => {
                let (secs, nanos, day_utc) = timestamp_parts(event.timestamp);
                tx.execute(
                    "INSERT INTO usage_events (
                         event_id, tool, model, session_id, is_subagent, subagent_id,
                         timestamp_secs, timestamp_nanos, day_utc,
                         input_tokens, output_tokens, thinking_tokens,
                         cache_read_tokens, cache_write_5m_tokens, cache_write_1h_tokens,
                         synced_at
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, NULL)",
                    params![
                        event.event_id,
                        event.tool.as_str(),
                        event.model,
                        event.session_id,
                        i64::from(event.is_subagent),
                        event.subagent_id,
                        secs,
                        nanos,
                        day_utc,
                        u64_to_i64(event.tokens.input_tokens),
                        u64_to_i64(event.tokens.output_tokens),
                        u64_to_i64(event.tokens.thinking_tokens),
                        u64_to_i64(event.tokens.cache_read_tokens),
                        u64_to_i64(event.tokens.cache_write_5m_tokens),
                        u64_to_i64(event.tokens.cache_write_1h_tokens),
                    ],
                )?;
                Ok(UpsertOutcome {
                    inserted: true,
                    tokens_increased: true,
                })
            }
            Some(prev) => {
                let merged = merge_events(&prev, event);
                let tokens_increased = merged.tokens != prev.tokens;
                let (secs, nanos, day_utc) = timestamp_parts(merged.timestamp);
                tx.execute(
                    "UPDATE usage_events
                     SET model = ?1,
                         session_id = ?2,
                         is_subagent = ?3,
                         subagent_id = ?4,
                         timestamp_secs = ?5,
                         timestamp_nanos = ?6,
                         day_utc = ?7,
                         input_tokens = ?8,
                         output_tokens = ?9,
                         thinking_tokens = ?10,
                         cache_read_tokens = ?11,
                         cache_write_5m_tokens = ?12,
                         cache_write_1h_tokens = ?13,
                         synced_at = CASE WHEN ?14 != 0 THEN NULL ELSE synced_at END
                     WHERE event_id = ?15",
                    params![
                        merged.model,
                        merged.session_id,
                        i64::from(merged.is_subagent),
                        merged.subagent_id,
                        secs,
                        nanos,
                        day_utc,
                        u64_to_i64(merged.tokens.input_tokens),
                        u64_to_i64(merged.tokens.output_tokens),
                        u64_to_i64(merged.tokens.thinking_tokens),
                        u64_to_i64(merged.tokens.cache_read_tokens),
                        u64_to_i64(merged.tokens.cache_write_5m_tokens),
                        u64_to_i64(merged.tokens.cache_write_1h_tokens),
                        i64::from(tokens_increased),
                        merged.event_id,
                    ],
                )?;
                Ok(UpsertOutcome {
                    inserted: false,
                    tokens_increased,
                })
            }
        }
    }

    pub fn upsert_event(&mut self, event: &UsageEvent) -> Result<UpsertOutcome, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let outcome = Self::upsert_event_in_tx(&tx, event)?;
        tx.commit()?;
        Ok(outcome)
    }

    pub fn commit_scan_batch(
        &mut self,
        events: &[UsageEvent],
        cursor: &SourceCursor,
    ) -> Result<(), StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for event in events {
            Self::upsert_event_in_tx(&tx, event)?;
        }
        tx.execute(
            "INSERT INTO source_cursors (source_path, file_id, byte_offset, last_row_idx, checkpoint_json)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(source_path) DO UPDATE SET
                 file_id = excluded.file_id,
                 byte_offset = excluded.byte_offset,
                 last_row_idx = excluded.last_row_idx,
                 checkpoint_json = excluded.checkpoint_json",
            params![
                cursor.source_path,
                cursor.file_id,
                u64_to_i64(cursor.byte_offset),
                cursor.last_row_idx,
                cursor.checkpoint_json,
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn get_cursor(&self, source_path: &str) -> Result<Option<SourceCursor>, StoreError> {
        let cursor = self
            .conn
            .query_row(
                "SELECT source_path, file_id, byte_offset, last_row_idx, checkpoint_json
                 FROM source_cursors
                 WHERE source_path = ?1",
                params![source_path],
                |row| {
                    Ok(SourceCursor {
                        source_path: row.get(0)?,
                        file_id: row.get(1)?,
                        byte_offset: i64_to_u64(row.get(2)?),
                        last_row_idx: row.get(3)?,
                        checkpoint_json: row.get(4)?,
                    })
                },
            )
            .optional()?;
        Ok(cursor)
    }

    pub fn fetch_unsent_batch(&self, limit: usize) -> Result<Vec<UsageEvent>, StoreError> {
        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut stmt = self.conn.prepare(
            "SELECT event_id, tool, model, session_id, is_subagent, subagent_id,
                    timestamp_secs, timestamp_nanos,
                    input_tokens, output_tokens, thinking_tokens,
                    cache_read_tokens, cache_write_5m_tokens, cache_write_1h_tokens
             FROM usage_events
             WHERE synced_at IS NULL
             ORDER BY timestamp_secs ASC, timestamp_nanos ASC, event_id ASC
             LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit_i64], row_to_event)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn mark_synced(
        &mut self,
        event_ids: &[String],
        synced_at: DateTime<Utc>,
    ) -> Result<usize, StoreError> {
        if event_ids.is_empty() {
            return Ok(0);
        }
        let synced_secs = synced_at.timestamp();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut total = 0usize;
        {
            let mut stmt =
                tx.prepare("UPDATE usage_events SET synced_at = ?1 WHERE event_id = ?2")?;
            for id in event_ids {
                total += stmt.execute(params![synced_secs, id])?;
            }
        }
        tx.commit()?;
        Ok(total)
    }

    pub fn query_grouped(&self, filter: &QueryFilter) -> Result<Vec<GroupedUsage>, StoreError> {
        let (where_sql, values) = build_filter_clause(filter);
        let sql = format!(
            "SELECT tool, model, is_subagent,
                    COALESCE(SUM(input_tokens), 0),
                    COALESCE(SUM(output_tokens), 0),
                    COALESCE(SUM(thinking_tokens), 0),
                    COALESCE(SUM(cache_read_tokens), 0),
                    COALESCE(SUM(cache_write_5m_tokens), 0),
                    COALESCE(SUM(cache_write_1h_tokens), 0),
                    COUNT(*)
             FROM usage_events{where_sql}
             GROUP BY tool, model, is_subagent
             ORDER BY tool ASC, model ASC, is_subagent ASC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt
            .query_map(params_from_iter(values), |row| {
                let tool_str: String = row.get(0)?;
                let tool = Tool::from_str(&tool_str).map_err(|err| {
                    rusqlite::Error::FromSqlConversionFailure(
                        0,
                        rusqlite::types::Type::Text,
                        Box::new(err),
                    )
                })?;
                let model: String = row.get(1)?;
                let is_subagent_i: i64 = row.get(2)?;
                Ok(GroupedUsage {
                    tool,
                    model,
                    is_subagent: is_subagent_i != 0,
                    tokens: TokenCounts {
                        input_tokens: i64_to_u64(row.get(3)?),
                        output_tokens: i64_to_u64(row.get(4)?),
                        thinking_tokens: i64_to_u64(row.get(5)?),
                        cache_read_tokens: i64_to_u64(row.get(6)?),
                        cache_write_5m_tokens: i64_to_u64(row.get(7)?),
                        cache_write_1h_tokens: i64_to_u64(row.get(8)?),
                    },
                    event_count: i64_to_u64(row.get(9)?),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn query_daily(&self, filter: &QueryFilter) -> Result<Vec<DailyUsage>, StoreError> {
        let (where_sql, values) = build_filter_clause(filter);
        let sql = format!(
            "SELECT day_utc, tool, model, is_subagent,
                    COALESCE(SUM(input_tokens), 0),
                    COALESCE(SUM(output_tokens), 0),
                    COALESCE(SUM(thinking_tokens), 0),
                    COALESCE(SUM(cache_read_tokens), 0),
                    COALESCE(SUM(cache_write_5m_tokens), 0),
                    COALESCE(SUM(cache_write_1h_tokens), 0),
                    COUNT(*)
             FROM usage_events{where_sql}
             GROUP BY day_utc, tool, model, is_subagent
             ORDER BY day_utc ASC, tool ASC, model ASC, is_subagent ASC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt
            .query_map(params_from_iter(values), |row| {
                let day_utc: String = row.get(0)?;
                let tool_str: String = row.get(1)?;
                let tool = Tool::from_str(&tool_str).map_err(|err| {
                    rusqlite::Error::FromSqlConversionFailure(
                        1,
                        rusqlite::types::Type::Text,
                        Box::new(err),
                    )
                })?;
                let model: String = row.get(2)?;
                let is_subagent_i: i64 = row.get(3)?;
                Ok(DailyUsage {
                    day_utc,
                    tool,
                    model,
                    is_subagent: is_subagent_i != 0,
                    tokens: TokenCounts {
                        input_tokens: i64_to_u64(row.get(4)?),
                        output_tokens: i64_to_u64(row.get(5)?),
                        thinking_tokens: i64_to_u64(row.get(6)?),
                        cache_read_tokens: i64_to_u64(row.get(7)?),
                        cache_write_5m_tokens: i64_to_u64(row.get(8)?),
                        cache_write_1h_tokens: i64_to_u64(row.get(9)?),
                    },
                    event_count: i64_to_u64(row.get(10)?),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn query_events(&self, filter: &QueryFilter) -> Result<Vec<UsageEvent>, StoreError> {
        let (where_sql, values) = build_filter_clause(filter);
        let sql = format!(
            "SELECT event_id, tool, model, session_id, is_subagent, subagent_id,
                    timestamp_secs, timestamp_nanos,
                    input_tokens, output_tokens, thinking_tokens,
                    cache_read_tokens, cache_write_5m_tokens, cache_write_1h_tokens
             FROM usage_events{where_sql}
             ORDER BY timestamp_secs ASC, timestamp_nanos ASC, event_id ASC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt
            .query_map(params_from_iter(values), row_to_event)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn count_events(&self) -> Result<u64, StoreError> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM usage_events", [], |r| r.get(0))?;
        Ok(i64_to_u64(count))
    }

    pub fn table_columns(&self, table: &str) -> Result<Vec<String>, StoreError> {
        let escaped = table.replace('"', "\"\"");
        let sql = format!("PRAGMA table_info(\"{escaped}\")");
        let mut stmt = self.conn.prepare(&sql)?;
        let cols = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(cols)
    }
}

pub fn effective_jsonl_cursor(
    source_path: &str,
    saved: Option<&SourceCursor>,
    current_file_id: Option<&str>,
    current_size: u64,
) -> SourceCursor {
    let Some(prev) = saved else {
        return SourceCursor {
            source_path: source_path.to_owned(),
            file_id: current_file_id.map(str::to_owned),
            byte_offset: 0,
            last_row_idx: None,
            checkpoint_json: None,
        };
    };

    let file_id_changed = match (prev.file_id.as_deref(), current_file_id) {
        (Some(old), Some(cur)) => old != cur,
        _ => false,
    };
    let shrunk = current_size < prev.byte_offset;

    if file_id_changed || shrunk {
        SourceCursor {
            source_path: source_path.to_owned(),
            file_id: current_file_id.map(str::to_owned),
            byte_offset: 0,
            last_row_idx: None,
            checkpoint_json: None,
        }
    } else {
        SourceCursor {
            source_path: source_path.to_owned(),
            file_id: current_file_id
                .map(str::to_owned)
                .or_else(|| prev.file_id.clone()),
            byte_offset: prev.byte_offset,
            last_row_idx: prev.last_row_idx,
            checkpoint_json: prev.checkpoint_json.clone(),
        }
    }
}
