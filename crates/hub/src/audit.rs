use std::io::Write;
use std::sync::{Arc, Mutex};

use serde_json::json;

use crate::HubState;

pub type AuditWriter = Arc<Mutex<dyn Write + Send>>;

impl HubState {
    pub(super) fn audit(&self, event: &str, machine_id: Option<&str>, outcome: &str) {
        let line = json!({
            "ts_us": self.clock.now_us(),
            "event": event,
            "machine_id": machine_id,
            "outcome": outcome,
        });
        if let Ok(mut writer) = self.audit.lock() {
            let _ = writeln!(writer, "{line}");
            let _ = writer.flush();
        }
    }
}
