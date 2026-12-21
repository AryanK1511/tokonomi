use std::collections::BTreeSet;
use std::path::Path;

use diesel::prelude::*;
use diesel::sqlite::Sqlite;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use tokonomi_core::model::{SubagentFilter, TokenCounts, Tool, UsageEvent, merge_events};
use tokonomi_core::num::{to_i64, to_u64};

use crate::connection::read_only;
use crate::cursors::write_source_cursor;
use crate::hub::{UsageQueryFilter, parse_tool};
use crate::schema::{machines, usage_events};
use crate::sessions::refresh_session;
use crate::{SourceCursor, StoreError, TokonomiStore};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct QueryFilter {
    pub since: Option<Timestamp>,
    pub until: Option<Timestamp>,
    pub tool: Option<Tool>,
    pub model: Option<String>,
    pub subagents: SubagentFilter,
}

#[derive(Clone, PartialEq, Insertable, Queryable, QueryableByName, Selectable)]
#[diesel(treat_none_as_default_value = false)]
#[diesel(table_name = usage_events)]
#[diesel(check_for_backend(Sqlite))]
pub(crate) struct EventRow {
    pub(crate) machine_id: String,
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
    actual_spend_nanodollars: Option<String>,
    billing_observed_us: Option<String>,
}

fn event_to_row(machine_id: &str, e: &UsageEvent) -> Result<EventRow, StoreError> {
    Ok(EventRow {
        billing_observed_us: e
            .billing_observed_us
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?,
        machine_id: machine_id.to_owned(),
        provider: e.provider.clone(),
        actual_spend_nanodollars: e.actual_spend_nanodollars.map(|n| n.to_string()),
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
    })
}

pub(crate) fn row_to_event(r: EventRow) -> Result<UsageEvent, StoreError> {
    Ok(UsageEvent {
        billing_observed_us: r
            .billing_observed_us
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?,
        provider: r.provider,
        actual_spend_nanodollars: r
            .actual_spend_nanodollars
            .map(|s| s.parse::<u64>())
            .transpose()
            .map_err(|e| StoreError::Database(e.to_string()))?,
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

pub(crate) fn upsert_events(
    conn: &mut SqliteConnection,
    machine: &str,
    batch: &[UsageEvent],
) -> Result<u64, StoreError> {
    let mut inserted = 0;
    let mut touched = BTreeSet::new();
    for event in batch {
        if event.response_hash.is_some() {
            diesel::sql_query("INSERT OR IGNORE INTO usage_receipts(machine,event) VALUES (?,?)")
                .bind::<diesel::sql_types::Text, _>(machine)
                .bind::<diesel::sql_types::Text, _>(&event.event_id)
                .execute(conn)?;
        }
        let prior = usage_events::table
            .find((machine, &event.event_id))
            .select(EventRow::as_select())
            .first(conn)
            .optional()?;
        let next = match prior {
            Some(row) => {
                let old = row_to_event(row.clone())?;
                let merged = event_to_row(machine, &merge_events(&old, event))?;
                if row == merged {
                    continue;
                }
                touched.insert((row.tool, row.session_id));
                merged
            }
            None => {
                inserted += 1;
                event_to_row(machine, event)?
            }
        };
        touched.insert((next.tool.clone(), next.session_id.clone()));
        // A changed response, even a metadata-only correction, must be uploaded again.
        // Replacing the complete row resets synced_at. Identical replays skipped above keep it.
        diesel::replace_into(usage_events::table)
            .values(&next)
            .execute(conn)?;
    }
    for (tool, session_id) in &touched {
        refresh_session(conn, machine, tool, session_id)?;
    }
    Ok(inserted)
}

impl TokonomiStore {
    pub fn reconcile_local_projects(
        &self,
        mut resolve: impl FnMut(&str) -> Option<String>,
    ) -> Result<(), StoreError> {
        use crate::schema::{sessions as s, trace_chunks as t, usage_events as e};
        let local = &self.local_machine_id;
        let projects = e::table
            .filter(e::machine_id.eq(local))
            .select(e::project)
            .union(t::table.filter(t::machine_id.eq(local)).select(t::project))
            .load::<Option<String>>(&mut *self.conn()?)?;
        let mut corrections = std::collections::BTreeMap::<String, Vec<String>>::new();
        for path in projects.into_iter().flatten() {
            if let Some(origin) = resolve(&path)
                && origin != path
            {
                corrections.entry(origin).or_default().push(path);
            }
        }
        if corrections.is_empty() {
            return Ok(());
        }
        self.conn()?.immediate_transaction(|conn| {
            for (origin, paths) in corrections {
                diesel::update(
                    e::table
                        .filter(e::machine_id.eq(local))
                        .filter(e::project.eq_any(&paths)),
                )
                .set((e::project.eq(&origin), e::synced_at.eq(None::<i64>)))
                .execute(conn)?;
                diesel::update(
                    s::table
                        .filter(s::machine_id.eq(local))
                        .filter(s::project.eq_any(&paths)),
                )
                .set(s::project.eq(&origin))
                .execute(conn)?;
                diesel::update(
                    t::table
                        .filter(t::machine_id.eq(local))
                        .filter(t::project.eq_any(&paths)),
                )
                .set(t::project.eq(&origin))
                .execute(conn)?;
            }
            Ok(())
        })
    }

    pub fn commit_local_scan_batch(
        &mut self,
        cursor: &SourceCursor,
        events: &[UsageEvent],
    ) -> Result<u64, StoreError> {
        self.commit_local_scan_batch_if(cursor, events, || true)
    }

    pub fn commit_local_scan_batch_if(
        &mut self,
        cursor: &SourceCursor,
        events: &[UsageEvent],
        allowed: impl Fn() -> bool,
    ) -> Result<u64, StoreError> {
        self.commit_scan_with_limits(cursor, events, &[], allowed)
    }

    pub fn commit_scan_with_limits(
        &mut self,
        cursor: &SourceCursor,
        events: &[UsageEvent],
        limits: &[crate::PlanUsage],
        allowed: impl Fn() -> bool,
    ) -> Result<u64, StoreError> {
        let mut discarded = false;
        let result = self.conn()?.immediate_transaction(|conn| {
            crate::limits::record(conn, limits)?;
            let inserted = upsert_events(conn, &self.local_machine_id, events)?;
            write_source_cursor(conn, cursor)?;
            if !allowed() {
                discarded = true;
                return Err(StoreError::from(diesel::result::Error::RollbackTransaction));
            }
            Ok(inserted)
        });
        if discarded { Ok(0) } else { result }
    }

    pub fn ingest_remote_events(
        &mut self,
        machine_id: &str,
        events: &[UsageEvent],
    ) -> Result<u64, StoreError> {
        self.conn()?
            .immediate_transaction(|conn| upsert_events(conn, machine_id, events))
    }

    pub fn list_usage_events(
        &self,
        machine_id: Option<&str>,
    ) -> Result<Vec<(String, UsageEvent)>, StoreError> {
        use usage_events::dsl as e;
        let mut query = e::usage_events
            .select(EventRow::as_select())
            .order((e::machine_id, e::timestamp_us, e::event_id))
            .into_boxed();
        if let Some(id) = machine_id {
            query = query.filter(e::machine_id.eq(id));
        }
        query
            .load(&mut *self.conn()?)?
            .into_iter()
            .map(|row| Ok((row.machine_id.clone(), row_to_event(row)?)))
            .collect()
    }

    pub(crate) fn query_events(
        &self,
        filter: &UsageQueryFilter,
        model: Option<&str>,
    ) -> Result<Vec<EventRow>, StoreError> {
        use usage_events::dsl as e;
        let mut query = e::usage_events
            .select(EventRow::as_select())
            .order((e::timestamp_us, e::machine_id, e::event_id))
            .into_boxed();
        if let Some(since) = filter.since_us {
            query = query.filter(e::timestamp_us.ge(since));
        }
        if let Some(until) = filter.until_us {
            query = query.filter(e::timestamp_us.lt(until));
        }
        if let Some(tool) = &filter.tool {
            query = query.filter(e::tool.eq(tool.as_str()));
        }
        if let Some(machine) = &filter.machine_id {
            query = query.filter(e::machine_id.eq(machine));
        }
        if let Some(model) = model {
            query = query.filter(e::model.eq(model));
        }
        if let Some(is_subagent) = filter.subagents.is_subagent() {
            query = query.filter(e::is_subagent.eq(is_subagent));
        }
        Ok(query.load(&mut *self.conn()?)?)
    }

    pub fn query_local_events(&self, filter: &QueryFilter) -> Result<Vec<UsageEvent>, StoreError> {
        let range = UsageQueryFilter {
            since_us: filter.since.map(Timestamp::as_microsecond),
            // The CLI passes the last included instant of its date range.
            until_us: filter.until.map(|t| t.as_microsecond().saturating_add(1)),
            tool: filter.tool,
            machine_id: Some(self.local_machine_id.clone()),
            subagents: filter.subagents,
        };
        let credits = self.credits(true)?;
        let mut events = self
            .query_events(&range, filter.model.as_deref())?
            .into_iter()
            .map(row_to_event)
            .collect::<Result<Vec<_>, _>>()?;
        events.retain_mut(|e| credits.include(&self.local_machine_id, e));
        Ok(events)
    }

    pub fn list_local_unsynced_events(&self, limit: usize) -> Result<Vec<UsageEvent>, StoreError> {
        self.list_local_unsynced_events_after(None, limit)
    }

    pub fn list_local_unsynced_events_after(
        &self,
        after: Option<(Timestamp, &str)>,
        limit: usize,
    ) -> Result<Vec<UsageEvent>, StoreError> {
        use usage_events::dsl as e;
        let mut query = e::usage_events
            .filter(e::machine_id.eq(&self.local_machine_id))
            .filter(e::synced_at.is_null())
            .select(EventRow::as_select())
            .order((e::timestamp_us, e::event_id))
            .limit(i64::try_from(limit).unwrap_or(i64::MAX))
            .into_boxed();
        if let Some((timestamp, id)) = after {
            let time = timestamp.as_microsecond();
            query = query.filter(
                e::timestamp_us
                    .gt(time)
                    .or(e::timestamp_us.eq(time).and(e::event_id.gt(id))),
            );
        }
        query
            .load(&mut *self.conn()?)?
            .into_iter()
            .map(row_to_event)
            .collect()
    }

    pub fn acknowledge_local_events(
        &mut self,
        sent: &[UsageEvent],
        synced_at: Timestamp,
    ) -> Result<u64, StoreError> {
        use usage_events::dsl as e;
        self.conn()?.immediate_transaction(|conn| {
            let mut acknowledged = 0;
            for event in sent {
                let pending = e::usage_events
                    .find((&self.local_machine_id, &event.event_id))
                    .filter(e::synced_at.is_null());
                // A scan may have changed billing evidence while the request was in flight.
                let current = pending
                    .select(EventRow::as_select())
                    .first(conn)
                    .optional()?;
                if let Some(row) = current
                    && row == event_to_row(&self.local_machine_id, event)?
                {
                    diesel::update(pending)
                        .set(e::synced_at.eq(synced_at.as_second()))
                        .execute(conn)?;
                    acknowledged += 1;
                }
            }
            diesel::sql_query("UPDATE usage_replacements SET pending=0 WHERE machine=? AND pending=1 AND NOT EXISTS (
                SELECT 1 FROM json_each(replacements) r LEFT JOIN usage_events u ON u.machine_id=usage_replacements.machine AND u.event_id=r.value
                WHERE u.synced_at IS NULL)")
                .bind::<diesel::sql_types::Text,_>(&self.local_machine_id).execute(conn)?;
            Ok(acknowledged)
        })
    }

    pub fn mark_local_events_synced(
        &mut self,
        event_ids: &[String],
        synced_at: Timestamp,
    ) -> Result<(), StoreError> {
        use usage_events::dsl as e;
        diesel::update(
            e::usage_events
                .filter(e::machine_id.eq(&self.local_machine_id))
                .filter(e::event_id.eq_any(event_ids)),
        )
        .set(e::synced_at.eq(synced_at.as_second()))
        .execute(&mut *self.conn()?)?;
        Ok(())
    }
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct LocalQueueStats {
    pub total_events: u64,
    pub synced_events: u64,
    pub unsynced_events: u64,
    pub last_synced_at_secs: Option<i64>,
}

pub fn query_local_queue_stats(path: &Path) -> Result<LocalQueueStats, StoreError> {
    use diesel::dsl::{count, count_star, max};
    let Some(mut conn) = read_only(path)? else {
        return Ok(LocalQueueStats::default());
    };
    let (total, synced, last) = usage_events::table
        .inner_join(machines::table)
        .filter(machines::is_local.eq(true))
        .select((
            count_star(),
            count(usage_events::synced_at),
            max(usage_events::synced_at),
        ))
        .first::<(i64, i64, Option<i64>)>(&mut conn)?;
    Ok(LocalQueueStats {
        total_events: to_u64(total),
        synced_events: to_u64(synced),
        unsynced_events: to_u64(total - synced),
        last_synced_at_secs: last,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use tokonomi_core::model::TokenCounts;

    fn event(id: &str) -> UsageEvent {
        UsageEvent {
            provider: None,
            billing_observed_us: None,
            actual_spend_nanodollars: None,
            response_hash: None,
            event_id: id.to_owned(),
            tool: Tool::Codex,
            model: "model".to_owned(),
            session_id: "session".to_owned(),
            is_subagent: false,
            subagent_id: None,
            timestamp: Timestamp::UNIX_EPOCH,
            tokens: TokenCounts::default(),
            project: None,
            parent_session_id: None,
        }
    }

    #[test]
    fn project_corrections_only_requeue_changed_local_events()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut store = TokonomiStore::open_in_memory()?;
        let local = store.local_machine_id()?;
        store.create_remote_machine("remote", "other", &[1; 32], 0)?;
        let path = "~/worktrees/topic";
        let origin = "github.com/team/app";
        let mut old = event("a");
        old.project = Some(path.into());
        old.tokens.input_tokens = 42;
        let mut nested = event("b");
        nested.project = Some(format!("{path}/src"));
        let batch = [old, nested, event("c")];
        store.commit_local_scan_batch(&SourceCursor::default(), &batch)?;
        store.ingest_remote_events("remote", &batch)?;
        store.mark_local_events_synced(
            &["a".into(), "b".into(), "c".into()],
            Timestamp::UNIX_EPOCH,
        )?;
        let resolve = |project: &str| {
            Path::new(project)
                .starts_with(path)
                .then(|| origin.to_owned())
        };
        store.reconcile_local_projects(resolve)?;
        let changed = store.list_local_unsynced_events(3)?;
        assert_eq!(changed.len(), 2);
        assert!(changed.iter().all(|e| e.project.as_deref() == Some(origin)));
        let sessions = store.list_sessions(Some(&local))?;
        assert_eq!(sessions[0].project.as_deref(), Some(origin));
        assert_eq!(sessions[0].tokens.input_tokens, 42);
        assert_eq!(sessions[0].event_count, 3);
        assert_eq!(
            store.list_sessions(Some("remote"))?[0].project.as_deref(),
            Some(path)
        );
        assert_eq!(
            store.acknowledge_local_events(&changed, Timestamp::UNIX_EPOCH)?,
            2
        );
        store.reconcile_local_projects(resolve)?;
        assert!(store.list_local_unsynced_events(3)?.is_empty());
        Ok(())
    }

    // Covers: R-PASS-5
    #[test]
    fn deselected_usage_rolls_back_events_totals_and_checkpoint() -> Result<(), StoreError> {
        let mut store = TokonomiStore::open_in_memory()?;
        let cursor = SourceCursor {
            source_path: "removed".into(),
            byte_offset: 99,
            ..Default::default()
        };
        assert_eq!(
            store.commit_local_scan_batch_if(&cursor, &[event("excluded")], || false)?,
            0
        );
        assert!(store.get_source_cursor("removed")?.is_none());
        assert!(store.list_sessions(None)?.is_empty());
        assert!(store.list_usage_events(None)?.is_empty());
        Ok(())
    }

    // Covers: R-ST-1, R-ST-5
    #[test]
    fn acknowledgements_count_only_unchanged_unsynced_events() -> Result<(), StoreError> {
        let mut store = TokonomiStore::open_in_memory()?;
        let sent = ["a", "b", "changed", "synced"].map(event);
        let cursor = SourceCursor::default();
        store.commit_local_scan_batch(&cursor, &sent)?;
        let mut changed = sent[2].clone();
        changed.tokens.output_tokens = 5;
        store.commit_local_scan_batch(&cursor, std::slice::from_ref(&changed))?;
        store.mark_local_events_synced(
            std::slice::from_ref(&sent[3].event_id),
            Timestamp::UNIX_EPOCH,
        )?;

        for expected in [2, 0] {
            assert_eq!(
                store.acknowledge_local_events(&sent, Timestamp::UNIX_EPOCH)?,
                expected
            );
            assert_eq!(
                store.list_local_unsynced_events(sent.len())?,
                std::slice::from_ref(&changed)
            );
        }
        Ok(())
    }
}
