#![expect(clippy::todo, reason = "storage stubs pending implement-spec")]

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent};
use tokonomi_core::trace::TraceDocKind;

pub const SEARCH_LIMIT_CAP: usize = 200;

#[derive(Debug, Error)]
pub enum BlobError {
    #[error("blob already exists with different bytes: {0}")]
    AlreadyExists(String),
    #[error("invalid blob key: {0}")]
    InvalidKey(String),
    #[error("blob io error: {0}")]
    Io(#[from] std::io::Error),
}

pub trait ChunkBlobStore: Send + Sync + fmt::Debug {
    fn put(&self, key: &str, bytes: &[u8]) -> Result<(), BlobError>;
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, BlobError>;
    fn delete(&self, key: &str) -> Result<(), BlobError>;
    fn exists(&self, key: &str) -> Result<bool, BlobError>;
}

#[derive(Clone, Debug)]
pub struct LocalFsBlobStore {
    root: PathBuf,
}

impl LocalFsBlobStore {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl ChunkBlobStore for LocalFsBlobStore {
    fn put(&self, _key: &str, _bytes: &[u8]) -> Result<(), BlobError> {
        todo!()
    }

    fn get(&self, _key: &str) -> Result<Option<Vec<u8>>, BlobError> {
        todo!()
    }

    fn delete(&self, _key: &str) -> Result<(), BlobError> {
        todo!()
    }

    fn exists(&self, _key: &str) -> Result<bool, BlobError> {
        todo!()
    }
}

#[derive(Debug, Error)]
pub enum HubStoreError {
    #[error("hub store database error: {0}")]
    Database(String),
    #[error("hub store migration error: {0}")]
    Migration(String),
    #[error("hub.sqlite was written by a newer Tokonomi (migration {0}); upgrade Tokonomi")]
    NewerSchema(String),
    #[error(transparent)]
    Blob(#[from] BlobError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewMachine {
    pub machine_id: String,
    pub hostname: String,
    pub secret_hash: Vec<u8>,
    pub created_at_us: i64,
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct IngestOutcome {
    pub inserted: u64,
    pub updated: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SessionRollup {
    pub machine_id: String,
    pub tool: Tool,
    pub session_id: String,
    pub project: Option<String>,
    pub parent_session_id: Option<String>,
    pub is_subagent: bool,
    pub first_event_us: i64,
    pub last_event_us: i64,
    pub event_count: u64,
    pub tokens: TokenCounts,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChunkUpload {
    pub machine_id: String,
    pub tool: Tool,
    pub session_id: String,
    pub source_hash: String,
    pub seq: u64,
    pub sha256: String,
    pub parser_version: i64,
    pub compressed: Vec<u8>,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum PutChunkOutcome {
    Stored,
    AlreadyStored,
    Conflict,
    ChecksumMismatch,
}

impl PutChunkOutcome {
    pub fn http_status(self) -> u16 {
        match self {
            Self::Stored | Self::AlreadyStored => 200,
            Self::Conflict => 409,
            Self::ChecksumMismatch => 400,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TraceChunkRecord {
    pub machine_id: String,
    pub tool: Tool,
    pub session_id: String,
    pub source_hash: String,
    pub seq: u64,
    pub sha256: String,
    pub blob_key: String,
    pub compressed_bytes: u64,
    pub parser_version: i64,
    pub indexed_at_us: Option<i64>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct IndexReport {
    pub indexed: u64,
    pub skipped: u64,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SearchFilter {
    pub machine_id: Option<String>,
    pub tool: Option<Tool>,
    pub project: Option<String>,
    pub session_id: Option<String>,
    pub since_us: Option<i64>,
    pub until_us: Option<i64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TraceHit {
    pub machine_id: String,
    pub tool: Tool,
    pub session_id: String,
    pub source_hash: String,
    pub seq: u64,
    pub kind: TraceDocKind,
    pub timestamp_us: Option<i64>,
    pub snippet: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TraceDeletion {
    Session {
        machine_id: String,
        tool: Tool,
        session_id: String,
    },
    Project {
        project: String,
    },
    Machine {
        machine_id: String,
    },
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct DeletionReport {
    pub chunks_deleted: u64,
}

#[derive(Debug)]
pub struct HubStore {
    _private: (),
}

impl HubStore {
    pub fn open(_path: &Path) -> Result<Self, HubStoreError> {
        todo!()
    }

    pub fn journal_mode(&self) -> Result<String, HubStoreError> {
        todo!()
    }

    pub fn busy_timeout_ms(&self) -> Result<i64, HubStoreError> {
        todo!()
    }

    pub fn synchronous_mode(&self) -> Result<i64, HubStoreError> {
        todo!()
    }

    pub fn table_names(&self) -> Result<Vec<String>, HubStoreError> {
        todo!()
    }

    pub fn create_machine(&self, _machine: &NewMachine) -> Result<(), HubStoreError> {
        todo!()
    }

    pub fn ingest_events(
        &self,
        _machine_id: &str,
        _events: &[UsageEvent],
    ) -> Result<IngestOutcome, HubStoreError> {
        todo!()
    }

    pub fn list_usage_events(&self, _machine_id: &str) -> Result<Vec<UsageEvent>, HubStoreError> {
        todo!()
    }

    pub fn list_sessions(
        &self,
        _machine_id: Option<&str>,
    ) -> Result<Vec<SessionRollup>, HubStoreError> {
        todo!()
    }

    pub fn put_trace_chunk(
        &self,
        _blobs: &dyn ChunkBlobStore,
        _upload: &ChunkUpload,
    ) -> Result<PutChunkOutcome, HubStoreError> {
        todo!()
    }

    pub fn list_trace_chunks(
        &self,
        _machine_id: Option<&str>,
    ) -> Result<Vec<TraceChunkRecord>, HubStoreError> {
        todo!()
    }

    pub fn index_pending(
        &self,
        _blobs: &dyn ChunkBlobStore,
        _now_us: i64,
    ) -> Result<IndexReport, HubStoreError> {
        todo!()
    }

    pub fn reindex(
        &self,
        _blobs: &dyn ChunkBlobStore,
        _now_us: i64,
    ) -> Result<IndexReport, HubStoreError> {
        todo!()
    }

    pub fn search_traces(
        &self,
        _query: &str,
        _filter: &SearchFilter,
        _limit: usize,
    ) -> Result<Vec<TraceHit>, HubStoreError> {
        todo!()
    }

    pub fn delete_traces(
        &self,
        _blobs: &dyn ChunkBlobStore,
        _target: &TraceDeletion,
    ) -> Result<DeletionReport, HubStoreError> {
        todo!()
    }
}
