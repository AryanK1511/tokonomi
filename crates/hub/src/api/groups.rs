use std::collections::{BTreeMap, BTreeSet};

use axum::response::Response;
use tokonomi_core::model::{Tool, UsageEvent};
use tokonomi_store::hub::SessionRollup;

use crate::{HubState, error_response, store_err};

pub(super) type SessionKey = (String, Tool, String);

/// Resolve ancestry before applying activity filters. A parent need not have activity in the selected window.
pub(super) struct SessionGroups {
    pub sessions: BTreeMap<SessionKey, SessionRollup>,
    roots: BTreeMap<SessionKey, SessionKey>,
}

impl SessionGroups {
    pub(super) fn load(state: &HubState) -> Result<Self, Response> {
        let sessions: BTreeMap<_, _> = state
            .store
            .list_sessions(None)
            .map_err(|e| error_response(&store_err(e)))?
            .into_iter()
            .map(|s| ((s.machine_id.clone(), s.tool, s.session_id.clone()), s))
            .collect();
        let mut roots: BTreeMap<SessionKey, SessionKey> = BTreeMap::new();
        for key in sessions.keys() {
            if roots.contains_key(key) {
                continue;
            }
            let mut path = Vec::new();
            let mut seen = BTreeSet::new();
            let mut current = key;
            let root = loop {
                if let Some(root) = roots.get(current) {
                    break root.clone();
                }
                if !seen.insert(current) {
                    // A cycle has no highest ancestor. Pick the smallest ID on the cycle.
                    break path
                        .iter()
                        .rev()
                        .take_while(|&&k| k != current)
                        .copied()
                        .min()
                        .unwrap_or(current)
                        .min(current)
                        .clone();
                }
                path.push(current);
                let Some(parent) = &sessions[current].parent_session_id else {
                    break current.clone();
                };
                let Some((next, _)) =
                    sessions.get_key_value(&(current.0.clone(), current.1, parent.clone()))
                else {
                    break current.clone();
                };
                current = next;
            };
            for id in path {
                roots.insert(id.clone(), root.clone());
            }
        }
        Ok(Self { sessions, roots })
    }

    pub(super) fn root(&self, key: &SessionKey) -> SessionKey {
        self.roots.get(key).unwrap_or(key).clone()
    }

    pub(super) fn event_root(&self, machine: &str, event: &UsageEvent) -> SessionKey {
        self.root(&(machine.to_owned(), event.tool, event.session_id.clone()))
    }
}
