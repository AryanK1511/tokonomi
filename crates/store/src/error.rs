use thiserror::Error;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error(transparent)]
    Blob(#[from] tokonomi_core::blob::BlobError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error(
        "database was migrated by a newer Tokonomi (unknown migration {0}); upgrade Tokonomi to open it"
    )]
    NewerSchema(String),
    #[error(
        "database uses a schema from before the Tokonomi Store (migration {0}); move it aside and let Tokonomi create a new one"
    )]
    UnsupportedSchema(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Other(String),
}
