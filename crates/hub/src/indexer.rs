use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use tokonomi_store::hub::{DeletionReport, HubStore, IndexReport, TraceDeletion};

use crate::api::format_ts_us;
use crate::sse::{EventBroadcaster, HubStreamEvent};
use crate::{Clock, HubError, HubState, store_err};

pub const TRACE_INDEX_INTERVAL: Duration = Duration::from_secs(5);

fn poll_data_version(
    store: &HubStore,
    last: &Mutex<Option<i64>>,
    events: &EventBroadcaster,
    clock: &dyn Clock,
    local_machine_id: &str,
) -> Result<bool, HubError> {
    let current = store.data_version().map_err(store_err)?;
    let mut last = last.lock().map_err(store_err)?;
    let changed = last.is_some_and(|prev| prev != current);
    *last = Some(current);
    drop(last);
    if changed {
        events.send(HubStreamEvent::usage_updated(
            format_ts_us(clock.now_us()),
            local_machine_id.to_owned(),
            0,
        ));
    }
    Ok(changed)
}

impl HubState {
    pub fn poll_external_changes(&self) -> Result<bool, HubError> {
        poll_data_version(
            &self.store,
            &self.data_version,
            &self.events,
            self.clock.as_ref(),
            &self.local_machine_id,
        )
    }

    pub fn reindex_traces(&self) -> Result<IndexReport, HubError> {
        self.store
            .reindex(self.blobs.as_ref(), self.clock.now_us())
            .map_err(store_err)
    }

    pub fn delete_traces(&self, target: &TraceDeletion) -> Result<DeletionReport, HubError> {
        self.store
            .delete_traces(self.blobs.as_ref(), target)
            .map_err(store_err)
    }

    pub fn spawn_trace_indexer(&self, interval: Duration) {
        let store: Weak<HubStore> = Arc::downgrade(&self.store);
        let blobs = Arc::clone(&self.blobs);
        let clock = Arc::clone(&self.clock);
        let events = self.events.clone();
        let data_version = Arc::clone(&self.data_version);
        let local_machine_id = self.local_machine_id.clone();
        std::thread::spawn(move || {
            while let Some(store) = store.upgrade() {
                let _ = store.index_pending(blobs.as_ref(), clock.now_us());
                let _ = poll_data_version(
                    &store,
                    &data_version,
                    &events,
                    clock.as_ref(),
                    &local_machine_id,
                );
                drop(store);
                std::thread::sleep(interval);
            }
        });
    }
}
