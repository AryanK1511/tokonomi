use std::fmt;
use std::str::FromStr;
use std::sync::Mutex;

use diesel::sqlite::SqliteConnection;
use tokonomi_core::model::Tool;

use crate::HubStoreError;

mod connection;
mod deletion;
mod indexing;
mod search;
mod sessions;
mod telemetry;
mod traces;
mod transcript;
mod usage;

pub struct HubStore {
    conn: Mutex<SqliteConnection>,
}

impl fmt::Debug for HubStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HubStore").finish_non_exhaustive()
    }
}

fn to_i64(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

fn to_u64(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

fn parse_tool(s: &str) -> Result<Tool, HubStoreError> {
    Tool::from_str(s).map_err(|e| HubStoreError::Database(e.to_string()))
}
