use diesel::prelude::*;
use diesel::sql_types::Text;
use tokonomi_core::model::UsageEvent;

use super::{
    HubStore, HubStoreError, HubUsageEvent, IngestOutcome, SessionRollup, UsageQueryFilter,
};
use crate::events::{EventRow, row_to_event, upsert_events};

fn row_to_hub_event(row: EventRow) -> Result<HubUsageEvent, HubStoreError> {
    Ok(HubUsageEvent {
        machine_id: row.machine_id.clone(),
        event: row_to_event(row)?,
    })
}

impl HubStore {
    pub fn ingest_events(
        &self,
        machine_id: &str,
        events: &[UsageEvent],
    ) -> Result<IngestOutcome, HubStoreError> {
        self.conn()?.immediate_transaction(|conn| {
            Ok(IngestOutcome {
                inserted: upsert_events(conn, machine_id, events)?,
            })
        })
    }

    pub fn list_usage_events(&self, machine_id: &str) -> Result<Vec<UsageEvent>, HubStoreError> {
        Ok(self
            .0
            .list_usage_events(Some(machine_id))?
            .into_iter()
            .map(|(_, event)| event)
            .collect())
    }

    pub fn query_usage_events(
        &self,
        filter: &UsageQueryFilter,
    ) -> Result<Vec<HubUsageEvent>, HubStoreError> {
        self.query_events(filter, None)?
            .into_iter()
            .map(row_to_hub_event)
            .collect()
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
        let rows = diesel::sql_query(
            "SELECT * FROM usage_events
             WHERE (machine_id, tool, session_id) IN (
                 SELECT json_extract(value, '$[0]'), json_extract(value, '$[1]'), json_extract(value, '$[2]')
                 FROM json_each(?1)
             )"
        )
        .bind::<Text, _>(keys)
        .load::<EventRow>(&mut *self.conn()?)?;
        rows.into_iter().map(row_to_hub_event).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::{NewMachine, SessionListFilter};
    use jiff::Timestamp;
    use tokonomi_core::model::{TokenCounts, Tool};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn session_events_match_the_full_session_key() -> TestResult {
        let dir = tempfile::TempDir::new()?;
        let hub = HubStore::open(&dir.path().join("tokonomi.sqlite"))?;
        let event = |id: &str, tool, session: &str| UsageEvent {
            provider: None,
            billing_observed_us: None,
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
