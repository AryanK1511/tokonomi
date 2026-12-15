//! Keep all session steps, but give each confirmed response a single reporting owner.
use crate::{
    StoreError, TokonomiStore,
    events::{EventRow, row_to_event},
};
use diesel::prelude::*;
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

impl TokonomiStore {
    pub fn credits(&self, local_only: bool) -> Result<Credits, StoreError> {
        let mut result = Credits::default();
        let mut first = HashMap::<_, ((String, String), String)>::new();
        let mut conn = self.conn()?;
        let rows = diesel::sql_query(
            "SELECT e.* FROM usage_events e
           JOIN (SELECT tool,response_hash FROM usage_events WHERE response_hash IS NOT NULL
                 GROUP BY tool,response_hash HAVING count(*)>1) d
           ON e.tool=d.tool AND e.response_hash=d.response_hash
           LEFT JOIN usage_receipts r ON r.machine=e.machine_id AND r.event=e.event_id
           ORDER BY coalesce(r.original,0) DESC,r.receipt,e.machine_id,e.session_id,e.event_id",
        )
        .load::<EventRow>(&mut *conn)?;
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
