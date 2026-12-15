use std::collections::BTreeSet;

use jiff::Timestamp;
use rusqlite::{OptionalExtension, Row, Transaction, TransactionBehavior, params};
use tokonomi_core::model::{SubagentFilter, Tool, UsageEvent, merge_events};

use super::connection::TokonomiStore;
use super::schema::{limit_param, parse_tool, tokens_at};
use super::sessions::refresh_session;
use crate::error::StoreError;
use tokonomi_core::num::to_i64;

use super::cursors::SourceCursor;

const EVENT_COLUMNS: &str = "machine_id, event_id, tool, model, session_id, is_subagent, \
    subagent_id, project, parent_session_id, timestamp_us, input_tokens, output_tokens, \
    thinking_tokens, cache_read_tokens, cache_write_5m_tokens, cache_write_1h_tokens, provider, response_hash";

fn row_to_event(row: &Row<'_>) -> rusqlite::Result<(String, UsageEvent)> {
    let timestamp_us: i64 = row.get(9)?;
    Ok((
        row.get(0)?,
        UsageEvent {
            provider: row.get(16)?,
            billing_method: None,
            plan: None,
            actual_spend_nanodollars: None,
            response_hash: row.get(17)?,
            event_id: row.get(1)?,
            tool: parse_tool(&row.get::<_, String>(2)?)?,
            model: row.get(3)?,
            session_id: row.get(4)?,
            is_subagent: row.get(5)?,
            subagent_id: row.get(6)?,
            project: row.get(7)?,
            parent_session_id: row.get(8)?,
            timestamp: Timestamp::from_microsecond(timestamp_us).unwrap_or(Timestamp::UNIX_EPOCH),
            tokens: tokens_at(row, 10)?,
        },
    ))
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct QueryFilter {
    pub since: Option<Timestamp>,
    pub until: Option<Timestamp>,
    pub tool: Option<Tool>,
    pub model: Option<String>,
    pub subagents: SubagentFilter,
}

impl TokonomiStore {
    fn upsert_events_in_tx(
        tx: &Transaction<'_>,
        machine_id: &str,
        events: &[UsageEvent],
    ) -> Result<u64, StoreError> {
        let mut inserted = 0u64;
        let mut touched = BTreeSet::new();
        for event in events {
            let existing = tx
                .query_row(
                    &format!(
                        "SELECT {EVENT_COLUMNS} FROM usage_events
                         WHERE machine_id = ?1 AND event_id = ?2"
                    ),
                    params![machine_id, event.event_id],
                    row_to_event,
                )
                .optional()?;
            let (merged, reset_sync) = match existing {
                Some((_, prev)) => {
                    touched.insert((prev.tool.as_str().to_owned(), prev.session_id.clone()));
                    let merged = merge_events(&prev, event);
                    let increased = merged.tokens != prev.tokens;
                    (merged, increased)
                }
                None => {
                    inserted += 1;
                    (event.clone(), true)
                }
            };
            touched.insert((merged.tool.as_str().to_owned(), merged.session_id.clone()));
            let t = &merged.tokens;
            tx.execute(
                &format!(
                    "INSERT INTO usage_events ({EVENT_COLUMNS}, day_utc, synced_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                        ?16, ?17, ?18, ?19, NULL)
                     ON CONFLICT (machine_id, event_id) DO UPDATE SET
                        tool = excluded.tool, model = excluded.model,
                        session_id = excluded.session_id, is_subagent = excluded.is_subagent,
                        subagent_id = excluded.subagent_id, project = excluded.project,
                        parent_session_id = excluded.parent_session_id,
                        timestamp_us = excluded.timestamp_us, day_utc = excluded.day_utc,
                        input_tokens = excluded.input_tokens,
                        output_tokens = excluded.output_tokens,
                        thinking_tokens = excluded.thinking_tokens,
                        cache_read_tokens = excluded.cache_read_tokens,
                        cache_write_5m_tokens = excluded.cache_write_5m_tokens,
                        cache_write_1h_tokens = excluded.cache_write_1h_tokens,
                        provider = excluded.provider, response_hash = excluded.response_hash,
                        synced_at = CASE WHEN ?20 THEN NULL ELSE usage_events.synced_at END"
                ),
                params![
                    machine_id,
                    merged.event_id,
                    merged.tool.as_str(),
                    merged.model,
                    merged.session_id,
                    merged.is_subagent,
                    merged.subagent_id,
                    merged.project,
                    merged.parent_session_id,
                    merged.timestamp.as_microsecond(),
                    to_i64(t.input_tokens),
                    to_i64(t.output_tokens),
                    to_i64(t.thinking_tokens),
                    to_i64(t.cache_read_tokens),
                    to_i64(t.cache_write_5m_tokens),
                    to_i64(t.cache_write_1h_tokens),
                    merged.provider,
                    merged.response_hash,
                    merged.timestamp.strftime("%Y-%m-%d").to_string(),
                    reset_sync,
                ],
            )?;
        }
        for (tool, session_id) in &touched {
            refresh_session(tx, machine_id, tool, session_id)?;
        }
        Ok(inserted)
    }

    pub fn commit_local_scan_batch(
        &mut self,
        cursor: &SourceCursor,
        events: &[UsageEvent],
    ) -> Result<u64, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let inserted = Self::upsert_events_in_tx(&tx, &self.local_machine_id, events)?;
        tx.execute(
            "INSERT INTO source_cursors (source_path, file_id, byte_offset, last_row_idx,
                checkpoint_json) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (source_path) DO UPDATE SET file_id = excluded.file_id,
                byte_offset = excluded.byte_offset, last_row_idx = excluded.last_row_idx,
                checkpoint_json = excluded.checkpoint_json",
            params![
                cursor.source_path,
                cursor.file_id,
                to_i64(cursor.byte_offset),
                cursor.last_row_idx,
                cursor.checkpoint_json
            ],
        )?;
        tx.commit()?;
        Ok(inserted)
    }

    pub fn ingest_remote_events(
        &mut self,
        machine_id: &str,
        events: &[UsageEvent],
    ) -> Result<u64, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let inserted = Self::upsert_events_in_tx(&tx, machine_id, events)?;
        tx.commit()?;
        Ok(inserted)
    }

    pub fn list_usage_events(
        &self,
        machine_id: Option<&str>,
    ) -> Result<Vec<(String, UsageEvent)>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {EVENT_COLUMNS} FROM usage_events WHERE ?1 IS NULL OR machine_id = ?1
             ORDER BY machine_id, timestamp_us, event_id"
        ))?;
        let rows = stmt.query_map([machine_id], row_to_event)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn query_local_events(&self, filter: &QueryFilter) -> Result<Vec<UsageEvent>, StoreError> {
        let subagent = filter.subagents.is_subagent();
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {EVENT_COLUMNS} FROM usage_events
             WHERE machine_id = ?1
                AND (?2 IS NULL OR timestamp_us >= ?2) AND (?3 IS NULL OR timestamp_us <= ?3)
                AND (?4 IS NULL OR tool = ?4) AND (?5 IS NULL OR model = ?5)
                AND (?6 IS NULL OR is_subagent = ?6)
             ORDER BY timestamp_us, event_id"
        ))?;
        let rows = stmt.query_map(
            params![
                self.local_machine_id,
                filter.since.map(Timestamp::as_microsecond),
                filter.until.map(Timestamp::as_microsecond),
                filter.tool.as_ref().map(|t| t.as_str()),
                filter.model,
                subagent,
            ],
            |r| row_to_event(r).map(|(_, e)| e),
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn list_local_unsynced_events(&self, limit: usize) -> Result<Vec<UsageEvent>, StoreError> {
        self.list_local_unsynced_events_after(None, limit)
    }

    pub fn list_local_unsynced_events_after(
        &self,
        after: Option<(Timestamp, &str)>,
        limit: usize,
    ) -> Result<Vec<UsageEvent>, StoreError> {
        let (timestamp_us, id) = after.map_or((i64::MIN, ""), |(ts, id)| (ts.as_microsecond(), id));
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {EVENT_COLUMNS} FROM usage_events
             WHERE machine_id = ?1 AND synced_at IS NULL
             AND (timestamp_us, event_id) > (?2, ?3)
             ORDER BY timestamp_us, event_id LIMIT ?4"
        ))?;
        let rows = stmt.query_map(
            params![self.local_machine_id, timestamp_us, id, limit_param(limit)],
            |r| row_to_event(r).map(|(_, e)| e),
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn acknowledge_local_events(
        &mut self,
        sent: &[UsageEvent],
        synced_at: Timestamp,
    ) -> Result<u64, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut update = tx.prepare(
            "UPDATE usage_events SET synced_at = ?3
             WHERE machine_id = ?1 AND event_id = ?2 AND synced_at IS NULL
               AND input_tokens = ?4 AND output_tokens = ?5 AND thinking_tokens = ?6
               AND cache_read_tokens = ?7 AND cache_write_5m_tokens = ?8
               AND cache_write_1h_tokens = ?9",
        )?;
        let mut acknowledged = 0;
        for event in sent {
            let t = &event.tokens;
            if update.execute(params![
                self.local_machine_id,
                event.event_id,
                synced_at.as_second(),
                to_i64(t.input_tokens),
                to_i64(t.output_tokens),
                to_i64(t.thinking_tokens),
                to_i64(t.cache_read_tokens),
                to_i64(t.cache_write_5m_tokens),
                to_i64(t.cache_write_1h_tokens),
            ])? == 1
            {
                acknowledged += 1;
            }
        }
        drop(update);
        tx.commit()?;
        Ok(acknowledged)
    }

    pub fn mark_local_events_synced(
        &mut self,
        event_ids: &[String],
        synced_at: Timestamp,
    ) -> Result<(), StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for id in event_ids {
            tx.execute(
                "UPDATE usage_events SET synced_at = ?3 WHERE machine_id = ?1 AND event_id = ?2",
                params![self.local_machine_id, id, synced_at.as_second()],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokonomi_core::model::TokenCounts;

    // Covers: R-ST-1, R-ST-5
    #[test]
    fn acknowledgements_count_only_unchanged_unsynced_events() -> Result<(), StoreError> {
        let mut store = TokonomiStore::open_in_memory()?;
        let sent = ["a", "b", "changed", "synced"].map(|id| UsageEvent {
            provider: None,
            billing_method: None,
            plan: None,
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
        });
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
