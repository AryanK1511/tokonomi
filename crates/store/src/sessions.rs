use rusqlite::{Connection, Row, params};
use tokonomi_core::model::{TokenCounts, Tool};

use super::connection::TokonomiStore;
use super::schema::{parse_tool, tokens_at};
use crate::error::StoreError;
use tokonomi_core::num::to_u64;

pub const REFRESH_SESSION_SQL: &str = "
INSERT INTO sessions (machine_id, tool, session_id, project, parent_session_id, is_subagent,
    first_event_us, last_event_us, event_count, input_tokens, output_tokens, thinking_tokens,
    cache_read_tokens, cache_write_5m_tokens, cache_write_1h_tokens)
SELECT e.machine_id, e.tool, e.session_id,
    (SELECT p.project FROM usage_events p
      WHERE p.machine_id = e.machine_id AND p.tool = e.tool AND p.session_id = e.session_id
        AND p.project <> '' ORDER BY p.timestamp_us, p.event_id LIMIT 1),
    (SELECT p.parent_session_id FROM usage_events p
      WHERE p.machine_id = e.machine_id AND p.tool = e.tool AND p.session_id = e.session_id
        AND p.parent_session_id <> '' ORDER BY p.timestamp_us, p.event_id LIMIT 1),
    MAX(e.is_subagent), MIN(e.timestamp_us), MAX(e.timestamp_us), COUNT(*),
    SUM(e.input_tokens), SUM(e.output_tokens), SUM(e.thinking_tokens),
    SUM(e.cache_read_tokens), SUM(e.cache_write_5m_tokens), SUM(e.cache_write_1h_tokens)
FROM usage_events e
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

const SESSION_COLUMNS: &str = "machine_id, tool, session_id, project, parent_session_id, \
    is_subagent, first_event_us, last_event_us, event_count, input_tokens, output_tokens, \
    thinking_tokens, cache_read_tokens, cache_write_5m_tokens, cache_write_1h_tokens";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnifiedSessionRollup {
    pub machine_id: String,
    pub tool: Tool,
    pub session_id: String,
    pub project: Option<String>,
    pub parent_session_id: Option<String>,
    pub is_subagent: bool,
    pub first_event_us: i64,
    pub last_event_us: i64,
    pub event_count: u64,
    pub tokens: TokenCounts,
}

fn row_to_session(row: &Row<'_>) -> rusqlite::Result<UnifiedSessionRollup> {
    Ok(UnifiedSessionRollup {
        machine_id: row.get(0)?,
        tool: parse_tool(&row.get::<_, String>(1)?)?,
        session_id: row.get(2)?,
        project: row.get(3)?,
        parent_session_id: row.get(4)?,
        is_subagent: row.get(5)?,
        first_event_us: row.get(6)?,
        last_event_us: row.get(7)?,
        event_count: to_u64(row.get(8)?),
        tokens: tokens_at(row, 9)?,
    })
}

pub(super) fn refresh_session(
    conn: &Connection,
    machine_id: &str,
    tool: &str,
    session_id: &str,
) -> rusqlite::Result<()> {
    conn.execute(REFRESH_SESSION_SQL, params![machine_id, tool, session_id])?;
    Ok(())
}

impl TokonomiStore {
    pub fn list_sessions(
        &self,
        machine_id: Option<&str>,
    ) -> Result<Vec<UnifiedSessionRollup>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {SESSION_COLUMNS} FROM sessions WHERE ?1 IS NULL OR machine_id = ?1
             ORDER BY machine_id, tool, session_id"
        ))?;
        let rows = stmt.query_map([machine_id], row_to_session)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
