use std::collections::{BTreeSet, VecDeque};

use diesel::prelude::*;
use diesel::sql_types::Text;
use diesel::sqlite::Sqlite;
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent};

use super::usage::{EVENT_COLUMNS, HubEventRow, USAGE_TABLE, row_to_event};
use super::{HubStore, parse_tool, to_u64};
use crate::schema::{sessions, trace_chunks};
use crate::hub::{HubStoreError, SessionDetailRecord, SessionListFilter, SessionRollup};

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

impl HubStore {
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
}
