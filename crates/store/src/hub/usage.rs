use std::collections::BTreeSet;

use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Nullable, Text};
use diesel::sqlite::{Sqlite, SqliteConnection};
use jiff::Timestamp;
use tokonomi_core::model::{TokenCounts, UsageEvent, merge_events};
use tokonomi_store::REFRESH_SESSION_SQL;

use super::{HubStore, parse_tool, to_i64, to_u64};
use crate::schema::usage_events;
use crate::hub::{HubStoreError, HubUsageEvent, IngestOutcome, SessionRollup, UsageQueryFilter};

#[derive(Queryable, QueryableByName, Selectable)]
#[diesel(table_name = usage_events)]
#[diesel(check_for_backend(Sqlite))]
pub(super) struct HubEventRow {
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
    provider: Option<String>,
    response_hash: Option<String>,
}

pub(super) const USAGE_TABLE: &str = "usage_events";

pub(super) const EVENT_COLUMNS: &str = "machine_id, event_id, tool, model, session_id, is_subagent, \
    subagent_id, project, parent_session_id, timestamp_us, day_utc, input_tokens, output_tokens, \
    thinking_tokens, cache_read_tokens, cache_write_5m_tokens, cache_write_1h_tokens, provider, response_hash";

fn event_to_row(machine_id: &str, e: &UsageEvent) -> HubEventRow {
    HubEventRow {
        machine_id: machine_id.to_owned(),
        provider: e.provider.clone(),
        response_hash: e.response_hash.clone(),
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

pub(super) fn row_to_event(r: HubEventRow) -> Result<UsageEvent, HubStoreError> {
    Ok(UsageEvent {
        provider: r.provider,
        billing_method: None,
        plan: None,
        actual_spend_nanodollars: None,
        response_hash: r.response_hash,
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

impl HubStore {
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
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)
             ON CONFLICT (machine_id, event_id) DO UPDATE SET
                tool = excluded.tool, model = excluded.model, session_id = excluded.session_id,
                is_subagent = excluded.is_subagent, subagent_id = excluded.subagent_id,
                project = excluded.project, parent_session_id = excluded.parent_session_id,
                timestamp_us = excluded.timestamp_us, day_utc = excluded.day_utc,
                input_tokens = excluded.input_tokens, output_tokens = excluded.output_tokens,
                thinking_tokens = excluded.thinking_tokens,
                cache_read_tokens = excluded.cache_read_tokens,
                cache_write_5m_tokens = excluded.cache_write_5m_tokens,
                cache_write_1h_tokens = excluded.cache_write_1h_tokens,
                provider = excluded.provider, response_hash = excluded.response_hash",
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
        .bind::<Nullable<Text>, _>(&row.provider)
        .bind::<Nullable<Text>, _>(&row.response_hash)
        .execute(conn)?;
        Ok(())
    }

    pub fn ingest_events(
        &self,
        machine_id: &str,
        events: &[UsageEvent],
    ) -> Result<IngestOutcome, HubStoreError> {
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
                diesel::sql_query(REFRESH_SESSION_SQL)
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

    pub fn query_usage_events(
        &self,
        filter: &UsageQueryFilter,
    ) -> Result<Vec<HubUsageEvent>, HubStoreError> {
        let subagent = filter.subagents.is_subagent();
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
        .bind::<Nullable<Text>, _>(filter.tool.as_ref().map(|t| t.as_str()))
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::{NewMachine, SessionListFilter};
    use tokonomi_core::model::Tool;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn session_events_match_the_full_session_key() -> TestResult {
        let dir = tempfile::TempDir::new()?;
        let hub = HubStore::open(&dir.path().join("tokonomi.sqlite"))?;
        let event = |id: &str, tool, session: &str| UsageEvent {
            provider: None,
            billing_method: None,
            plan: None,
            actual_spend_nanodollars: None,
            response_hash: None,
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
}
