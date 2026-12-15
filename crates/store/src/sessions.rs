use std::collections::{BTreeSet, VecDeque};

use diesel::prelude::*;
use diesel::sql_types::Text;
use diesel::sqlite::Sqlite;
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent};

use crate::TokonomiStore;
use crate::events::{EventRow, row_to_event};
use crate::hub::{HubStore, parse_tool};
use crate::hub::{HubStoreError, SessionDetailRecord, SessionListFilter, SessionRollup};
use crate::schema::{sessions, trace_chunks, usage_events};
use tokonomi_core::num::to_u64;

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

impl TokonomiStore {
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
}

impl HubStore {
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
        if let Some(q) = filter.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            use usage_events::dsl as e;
            let literal = q
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            let pattern = format!("%{literal}%");
            let matching_model = e::usage_events
                .filter(e::machine_id.eq(se::machine_id))
                .filter(e::tool.eq(se::tool))
                .filter(e::session_id.eq(se::session_id))
                .filter(e::model.like(pattern.clone()).escape('\\'));
            query = query.filter(
                se::session_id
                    .like(pattern.clone())
                    .escape('\\')
                    .or(se::project.like(pattern).escape('\\'))
                    .or(diesel::dsl::exists(matching_model)),
            );
        }
        query
            .load(&mut *self.conn()?)?
            .into_iter()
            .map(session_row_to_rollup)
            .collect()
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
        let step_rows: Vec<EventRow> = diesel::sql_query(
            "SELECT * FROM usage_events
             WHERE machine_id = ?1 AND tool = ?2
                AND session_id IN (SELECT value FROM json_each(?3))
             ORDER BY timestamp_us, event_id",
        )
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
}

const REFRESH_SESSION_SQL: &str = "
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

pub(crate) fn refresh_session(
    conn: &mut SqliteConnection,
    machine_id: &str,
    tool: &str,
    session_id: &str,
) -> QueryResult<()> {
    let refreshed = diesel::sql_query(REFRESH_SESSION_SQL)
        .bind::<Text, _>(machine_id)
        .bind::<Text, _>(tool)
        .bind::<Text, _>(session_id)
        .execute(conn)?;
    if refreshed == 0 {
        diesel::delete(sessions::table.find((machine_id, tool, session_id))).execute(conn)?;
    }
    Ok(())
}
