use std::fmt;
use std::ops::Deref;
use std::path::Path;
use std::str::FromStr;

use crate::TokonomiStore;
use tokonomi_core::model::Tool;
use tokonomi_core::num::{to_i64, to_u64};

pub use crate::StoreError as HubStoreError;
pub use identity::{BrowserSession, Claim, Owner};
pub use machines::{Enrollment, EnrollmentOutcome, MachineCredential, MachineInfo};
pub use query_tokens::{QueryTokenInfo, QueryTokenRecord, QueryTokenScope};
pub use records::*;
pub use tokonomi_core::blob::{BlobError, ChunkBlobStore, LocalFsBlobStore};
pub use tokonomi_core::model::SubagentFilter;

mod deletion;
mod identity;
mod indexing;
mod machines;
mod query_tokens;
mod records;
mod search;
mod telemetry;
mod traces;
mod transcript;
mod usage;

/// Hub-specific operations over the same database and connection as the local collector.
#[derive(Clone)]
pub struct HubStore(TokonomiStore);

impl HubStore {
    pub fn open(path: &Path) -> Result<Self, HubStoreError> {
        Ok(Self::from_store(TokonomiStore::open(path)?))
    }

    pub fn from_store(store: TokonomiStore) -> Self {
        Self(store)
    }
}

impl Deref for HubStore {
    type Target = TokonomiStore;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl fmt::Debug for HubStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HubStore").finish_non_exhaustive()
    }
}

pub(crate) fn parse_tool(s: &str) -> Result<Tool, HubStoreError> {
    Tool::from_str(s).map_err(|e| HubStoreError::Database(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use diesel::connection::SimpleConnection;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn debug_hides_connection() -> TestResult {
        let dir = tempfile::TempDir::new()?;
        let hub = HubStore::open(&dir.path().join("tokonomi.sqlite"))?;
        assert_eq!(format!("{hub:?}"), "HubStore { .. }");
        Ok(())
    }

    #[test]
    fn reopening_creates_parent_dirs_and_keeps_known_migrations() -> TestResult {
        let dir = tempfile::TempDir::new()?;
        let db = dir.path().join("nested/hub/tokonomi.sqlite");
        drop(HubStore::open(&db)?);
        let hub = HubStore::open(&db)?;
        hub.conn()?.batch_execute("PRAGMA synchronous = FULL;")?;
        assert_eq!(hub.synchronous_mode()?, 2);
        Ok(())
    }
}
