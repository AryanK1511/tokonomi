use thiserror::Error;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error(transparent)]
    Blob(#[from] tokonomi_core::blob::BlobError),
    #[error("machine not found: {0}")]
    MachineNotFound(String),
    #[error("database error: {0}")]
    Database(String),
    #[error("migration error: {0}")]
    Migration(String),
    #[error(
        "database was migrated by a newer Tokonomi (unknown migration {0}); upgrade Tokonomi to open it"
    )]
    NewerSchema(String),
    #[error("unsupported Tokonomi database schema ({0}). Move it aside before creating a new one")]
    UnsupportedSchema(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Other(String),
}

impl From<diesel::result::Error> for StoreError {
    fn from(err: diesel::result::Error) -> Self {
        Self::Database(err.to_string())
    }
}

impl From<diesel::ConnectionError> for StoreError {
    fn from(err: diesel::ConnectionError) -> Self {
        Self::Database(err.to_string())
    }
}
