use crate::BlobError;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum HubStoreError {
    #[error("machine not found: {0}")]
    MachineNotFound(String),
    #[error("hub store database error: {0}")]
    Database(String),
    #[error("hub store migration error: {0}")]
    Migration(String),
    #[error("database was written by a newer Tokonomi (migration {0}); upgrade Tokonomi")]
    NewerSchema(String),
    #[error(transparent)]
    Blob(#[from] BlobError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl From<diesel::result::Error> for HubStoreError {
    fn from(err: diesel::result::Error) -> Self {
        Self::Database(err.to_string())
    }
}

impl From<diesel::ConnectionError> for HubStoreError {
    fn from(err: diesel::ConnectionError) -> Self {
        Self::Database(err.to_string())
    }
}
