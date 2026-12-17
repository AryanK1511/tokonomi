//! Keep all session steps, but give each confirmed response a single reporting owner.
use crate::{
    StoreError, TokonomiStore,
    events::{EventRow, row_to_event},
};
use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::Bool;
use std::collections::HashMap;
use tokonomi_core::model::{UsageEvent, merge_events};

#[derive(Default, Debug)]
pub struct Credits {
    copies: HashMap<(String, String), (String, String)>,
    owners: HashMap<(String, String), UsageEvent>,
}

impl Credits {
    pub fn owner(&self, machine: &str, event: &UsageEvent) -> Option<&(String, String)> {
        self.copies
            .get(&(machine.to_owned(), event.event_id.clone()))
    }

    pub fn include(&self, machine: &str, event: &mut UsageEvent) -> bool {
        if self.copies.is_empty() {
            return true;
        }
        let key = (machine.to_owned(), event.event_id.clone());
        if let Some(merged) = self.owners.get(&key) {
            event.tokens = merged.tokens;
            event.actual_spend_nanodollars = merged.actual_spend_nanodollars;
            event.provider.clone_from(&merged.provider);
        }
        !self.copies.contains_key(&key)
    }
}

#[derive(QueryableByName)]
struct CacheState {
    #[diesel(sql_type = Bool)]
    valid: bool,
}

fn duplicate_rows(conn: &mut SqliteConnection) -> Result<Vec<EventRow>, StoreError> {
    // Pin the key lookup and the matching rows to the same SQLite snapshot.
    conn.transaction(|db| {
        db.batch_execute(include_str!("credit_cache.sql"))?;
        let state = diesel::sql_query(
            "SELECT EXISTS(SELECT 1 FROM temp.credit_version
             WHERE version = (SELECT data_version FROM pragma_data_version())) AS valid",
        )
        .get_result::<CacheState>(db)?;
        if !state.valid {
            db.batch_execute(
                "DELETE FROM temp.credit_version;
                 INSERT INTO temp.credit_version SELECT data_version FROM pragma_data_version();
                 DELETE FROM temp.credit_keys;
                 INSERT INTO temp.credit_keys
                 SELECT tool,response_hash FROM usage_events WHERE response_hash IS NOT NULL
                 GROUP BY tool,response_hash HAVING count(*)>1;",
            )?;
        }
        Ok(diesel::sql_query(
            "SELECT e.* FROM temp.credit_keys d
             JOIN usage_events e ON e.tool=d.tool AND e.response_hash=d.response_hash
             LEFT JOIN usage_receipts r ON r.machine=e.machine_id AND r.event=e.event_id
             ORDER BY coalesce(r.original,0) DESC,r.receipt,e.machine_id,e.session_id,e.event_id",
        )
        .load::<EventRow>(db)?)
    })
}

impl TokonomiStore {
    pub fn credits(&self, local_only: bool) -> Result<Credits, StoreError> {
        let mut result = Credits::default();
        let mut first = HashMap::<_, ((String, String), String)>::new();
        let rows = duplicate_rows(&mut *self.conn()?)?;
        for row in rows {
            let machine = row.machine_id.clone();
            if local_only && machine != self.local_machine_id {
                continue;
            }
            let event = row_to_event(row)?;
            let Some(hash) = event.response_hash.as_ref() else {
                continue;
            };
            let key = (machine, event.event_id.clone());
            let identity = (event.tool, hash.clone());
            if let Some((owner, session)) = first.get(&identity) {
                let merged = result
                    .owners
                    .get_mut(owner)
                    .ok_or_else(|| StoreError::Other("missing response owner".into()))?;
                *merged = merge_events(merged, &event);
                result
                    .copies
                    .insert(key, (owner.0.clone(), session.clone()));
            } else {
                first.insert(identity, (key.clone(), event.session_id.clone()));
                result.owners.insert(key, event);
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::HubStore;
    use jiff::Timestamp;
    use tokonomi_core::model::{TokenCounts, Tool};

    // Covers: R-STOR-42
    #[test]
    fn refreshes_duplicate_keys_without_caching_owners() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("usage.sqlite");
        let mut local_store = TokonomiStore::open(&path)?;
        local_store.create_remote_machine("remote", "build", &[2; 32], 100)?;
        let hub = HubStore::from_store(local_store);
        let writer = HubStore::open(&path)?;
        let local = hub.local_machine_id()?;
        let event = UsageEvent {
            provider: None,
            billing_observed_us: None,
            actual_spend_nanodollars: None,
            response_hash: Some("shared".into()),
            event_id: "a".into(),
            tool: Tool::Codex,
            session_id: "original".into(),
            model: "model".into(),
            timestamp: Timestamp::UNIX_EPOCH,
            tokens: TokenCounts::default(),
            is_subagent: false,
            subagent_id: None,
            project: None,
            parent_session_id: None,
        };
        let copy = UsageEvent {
            session_id: "copy".into(),
            event_id: "b".into(),
            ..event.clone()
        };
        hub.ingest_events(&local, &[event])?;
        assert!(hub.credits(false)?.copies.is_empty());
        writer.ingest_events("remote", std::slice::from_ref(&copy))?;
        assert_eq!(
            hub.credits(false)?.owner("remote", &copy),
            Some(&(local, "original".into()))
        );
        assert!(hub.credits(true)?.copies.is_empty());
        // A warm lookup must reuse the keys, without writing another row.
        let changes = || {
            hub.connection().and_then(|mut c| {
                #[derive(QueryableByName)]
                struct Changes {
                    #[diesel(sql_type = diesel::sql_types::BigInt)]
                    n: i64,
                }
                Ok(diesel::sql_query("SELECT total_changes() AS n")
                    .get_result::<Changes>(&mut *c)?
                    .n)
            })
        };
        let before = changes()?;
        assert_eq!(hub.credits(false)?.copies.len(), 1);
        assert_eq!(before, changes()?);
        let run = |sql: &str| {
            hub.connection()?
                .batch_execute(sql)
                .map_err(StoreError::from)
        };
        run("UPDATE usage_events SET response_hash='different' WHERE machine_id='remote'")?;
        assert!(hub.credits(false)?.copies.is_empty());
        run("UPDATE usage_events SET response_hash='shared' WHERE machine_id='remote'")?;
        assert_eq!(hub.credits(false)?.copies.len(), 1);
        run("DELETE FROM usage_events WHERE machine_id='remote'")?;
        assert!(hub.credits(false)?.copies.is_empty());
        hub.ingest_events("remote", &[copy])?;
        assert_eq!(hub.credits(false)?.copies.len(), 1);
        Ok(())
    }
}
