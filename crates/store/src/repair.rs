//! Transactional replacement of old sequence-based observations.
use crate::{
    SourceCursor, StoreError, TokonomiStore, cursors::write_source_cursor, events::upsert_events,
    schema::usage_events as e,
};
use diesel::{prelude::*, sql_types::Text};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use tokonomi_core::model::{Tool, UsageEvent, compute_event_id};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Correction {
    pub superseded_event_id: String,
    pub replacement_event_ids: Vec<String>,
}

#[derive(QueryableByName)]
struct Replacement {
    #[diesel(sql_type=Text)]
    old_id: String,
    #[diesel(sql_type=Text)]
    replacements: String,
}

fn replace(
    conn: &mut SqliteConnection,
    machine: &str,
    change: &Correction,
    pending: bool,
) -> Result<(), StoreError> {
    let key = e::table.find((machine, &change.superseded_event_id));
    diesel::sql_query(
        "INSERT OR IGNORE INTO usage_replacements(machine,old_id,replacements,pending)
         VALUES (?,?,?,?)",
    )
    .bind::<Text, _>(machine)
    .bind::<Text, _>(&change.superseded_event_id)
    .bind::<Text, _>(serde_json::to_string(&change.replacement_event_ids)?)
    .bind::<diesel::sql_types::Bool, _>(pending)
    .execute(conn)?;
    // Each replacement stays in the same session. The batch refreshes it once.
    diesel::delete(key).execute(conn)?;
    Ok(())
}

impl TokonomiStore {
    pub fn pending_corrections(&self) -> Result<Vec<Correction>, StoreError> {
        diesel::sql_query(
            "SELECT old_id,replacements FROM usage_replacements
             WHERE machine=? AND pending=1 ORDER BY old_id",
        )
        .bind::<Text, _>(&self.local_machine_id)
        .load::<Replacement>(&mut *self.conn()?)?
        .into_iter()
        .map(|row| {
            Ok(Correction {
                superseded_event_id: row.old_id,
                replacement_event_ids: serde_json::from_str(&row.replacements)?,
            })
        })
        .collect()
    }

    pub fn repair_rollouts(
        &self,
        session: &str,
        cursors: &[SourceCursor],
        events: &[UsageEvent],
        positions: &[Vec<String>],
        limits: &[crate::PlanUsage],
    ) -> Result<bool, StoreError> {
        let machine = &self.local_machine_id;
        self.conn()?.immediate_transaction(|conn| {
            let old = e::table
                .filter(e::machine_id.eq(machine))
                .filter(e::tool.eq("codex"))
                .filter(e::session_id.eq(session))
                .select((e::event_id, e::synced_at, e::timestamp_us))
                .load::<(String, Option<i64>, i64)>(conn)?;
            let recovered: HashSet<_> = events
                .iter()
                .map(|e| (&e.event_id, e.timestamp.as_microsecond()))
                .collect();
            let mut superseded = HashMap::new();
            let mut current = HashSet::new();
            for (pos, ids) in positions.iter().enumerate() {
                let key = compute_event_id(Tool::Codex, session, &format!("seq:{pos}"));
                current.extend(ids.iter());
                if !ids.contains(&key) {
                    superseded.insert(key, ids);
                }
            }
            if old.iter().any(|(k, _, time)| {
                // A reused path or a truncated segment can have a familiar ordinal
                // without containing the observation previously stored there.
                !current.contains(k)
                    && !superseded
                        .get(k)
                        .is_some_and(|ids| ids.iter().any(|id| recovered.contains(&(id, *time))))
            }) {
                return Ok(false);
            }
            for (k, synced, _) in old {
                if let Some(ids) = superseded.get(&k) {
                    replace(
                        conn,
                        machine,
                        &Correction {
                            superseded_event_id: k,
                            replacement_event_ids: ids.to_vec(),
                        },
                        synced.is_some(),
                    )?;
                }
            }
            crate::limits::record(conn, limits)?;
            upsert_events(conn, machine, events)?;
            for cursor in cursors {
                write_source_cursor(conn, cursor)?;
            }
            Ok(true)
        })
    }

    pub fn ingest_corrected(
        &self,
        machine: &str,
        events: &[UsageEvent],
        changes: &[Correction],
        origins: &HashSet<String>,
    ) -> Result<(), StoreError> {
        let incoming: HashSet<_> = events.iter().map(|e| &e.event_id).collect();
        if changes.iter().any(|c| {
            c.replacement_event_ids.is_empty()
                || incoming.contains(&c.superseded_event_id)
                || c.replacement_event_ids
                    .iter()
                    .any(|id| !incoming.contains(id))
        }) {
            return Err(StoreError::Other("incomplete usage correction".into()));
        }
        self.conn()?.immediate_transaction(|conn| {
            for change in changes {
                let prior = e::table.find((machine,&change.superseded_event_id))
                    .select((e::tool,e::session_id))
                    .first::<(String,String)>(conn).optional()?;
                if let Some((tool,session))=prior && events.iter().any(|ev| {
                    change.replacement_event_ids.contains(&ev.event_id)
                        && (ev.tool.as_str()!=tool || ev.session_id!=session)
                }) {
                    return Err(StoreError::Other("unrelated usage correction".into()));
                }
                replace(conn, machine, change, false)?;
            }
            let retired: HashSet<String> = diesel::sql_query(
                "SELECT old_id,replacements FROM usage_replacements WHERE machine=? AND old_id IN (SELECT value FROM json_each(?))",
            )
            .bind::<Text, _>(machine)
            .bind::<Text,_>(serde_json::to_string(&incoming)?)
            .load::<Replacement>(conn)?
            .into_iter()
            .map(|r| r.old_id)
            .collect();
            let active = events
                .iter()
                .filter(|e| !retired.contains(&e.event_id))
                .cloned()
                .collect::<Vec<_>>();
            upsert_events(conn, machine, &active)?;
            for e in &active {
                if origins.contains(&e.event_id) {
                    diesel::sql_query(
                        "UPDATE usage_receipts SET original=1 WHERE machine=? AND event=?",
                    )
                    .bind::<Text, _>(machine)
                    .bind::<Text, _>(&e.event_id)
                    .execute(conn)?;
                }
            }
            Ok(())
        })
    }
}

#[derive(Debug)]
pub struct PendingRepair {
    pub tool: Tool,
    pub session: String,
    pub paths: Vec<std::path::PathBuf>,
}

impl TokonomiStore {
    pub fn pending_repairs(&self) -> Result<Vec<PendingRepair>, StoreError> {
        use crate::schema::source_cursors as c;
        let mut groups = std::collections::BTreeMap::<_, Vec<_>>::new();
        let checkpoints = c::table
            .filter(c::checkpoint_json.like("%\"event_seq\"%"))
            .filter(c::checkpoint_json.not_like("%\"identity_version\"%"))
            .select((c::source_path, c::checkpoint_json.assume_not_null()))
            .order(c::source_path)
            .load::<(String, String)>(&mut *self.conn()?)?;
        for (path, json) in checkpoints {
            if let Ok(data) = serde_json::from_str::<serde_json::Value>(&json)
                && let Some(id) = data["session_id"].as_str()
            {
                groups.entry(id.to_owned()).or_default().push(path.into());
            }
        }
        Ok(groups
            .into_iter()
            .map(|(session, paths)| PendingRepair {
                tool: Tool::Codex,
                session,
                paths,
            })
            .collect())
    }

    pub fn replacement_events(&self, ids: &[String]) -> Result<Vec<UsageEvent>, StoreError> {
        use crate::events::{EventRow, row_to_event};
        e::table
            .filter(e::machine_id.eq(&self.local_machine_id))
            .filter(e::event_id.eq_any(ids))
            .select(EventRow::as_select())
            .order(e::event_id)
            .load(&mut *self.conn()?)?
            .into_iter()
            .map(row_to_event)
            .collect()
    }
}
