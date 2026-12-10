mod blob;
mod hub;
pub mod schema;

use std::fmt;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokonomi_core::model::{TokenCounts, Tool};
use tokonomi_core::trace::TraceDocKind;

pub use blob::LocalFsBlobStore;
pub use hub::HubStore;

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
    SessionAnyTool {
        machine_id: String,
        session_id: String,
    },
    Project {
        project: String,
    },
    Machine {
        machine_id: String,
    },
    OlderThan {
        before_us: i64,
    },
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct DeletionReport {
    pub chunks_deleted: u64,
    pub sessions_deleted: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MachineRecord {
    pub machine_id: String,
    pub hostname: String,
    pub os: Option<String>,
    pub arch: Option<String>,
    pub agent_version: Option<String>,
    pub last_seen_at_us: Option<i64>,
    pub created_at_us: i64,
    pub revoked_at_us: Option<i64>,
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentFilter {
    #[default]
    All,
    Only,
    Exclude,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct UsageQueryFilter {
    pub since_us: Option<i64>,
    pub until_us: Option<i64>,
    pub tool: Option<Tool>,
    pub machine_id: Option<String>,
    pub subagents: SubagentFilter,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HubUsageEvent {
    pub machine_id: String,
    pub event: tokonomi_core::model::UsageEvent,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SessionListFilter {
    pub tool: Option<Tool>,
    pub machine_id: Option<String>,
    pub q: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionDetailRecord {
    pub session: SessionRollup,
    pub descendants: Vec<SessionRollup>,
    pub steps: Vec<tokonomi_core::model::UsageEvent>,
    pub has_traces: bool,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptTurnKind {
    Prompt,
    Reply,
    Thinking,
    ToolCall,
    ToolOutput,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TranscriptTurn {
    pub turn_index: usize,
    pub kind: TranscriptTurnKind,
    pub timestamp_us: Option<i64>,
    pub model: Option<String>,
    pub tool_name: Option<String>,
    pub content: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SessionTranscript {
    pub machine_id: String,
    pub tool: Tool,
    pub session_id: String,
    pub turns: Vec<TranscriptTurn>,
    pub skipped_chunks: u64,
}
