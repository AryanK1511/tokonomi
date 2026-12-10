#![expect(clippy::todo, reason = "storage stubs pending implement-spec")]

use serde::{Deserialize, Serialize};

use crate::model::{ParseWarning, Tool};

pub const CHUNK_TARGET_BYTES: usize = 1_048_576;
pub const MAX_LINE_BYTES: usize = 16_777_216;
pub const TAIL_FLUSH_IDLE_US: i64 = 300_000_000;
pub const BACKFILL_BYTES_PER_SEC: u64 = 1_048_576;
pub const TOOL_OUTPUT_INDEX_BYTES: usize = 4_096;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ChunkSplit {
    pub chunks: Vec<Vec<u8>>,
    pub consumed: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AntigravityExport {
    pub bytes: Vec<u8>,
    pub warnings: Vec<ParseWarning>,
    pub last_row_idx: Option<i64>,
    pub last_meta_idx: Option<i64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EncodedChunk {
    pub compressed: Vec<u8>,
    pub sha256: String,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TraceDocKind {
    Prompt,
    Reply,
    ToolCall,
    ToolOutput,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TraceDoc {
    pub kind: TraceDocKind,
    pub timestamp_us: Option<i64>,
    pub text: String,
}

pub fn compute_source_hash(
    _tool: Tool,
    _source_path: &str,
    _file_id: Option<&str>,
    _generation_us: i64,
) -> String {
    todo!()
}

pub fn split_jsonl_chunks(_pending: &[u8], _flush_tail: bool) -> ChunkSplit {
    todo!()
}

pub fn should_flush_tail(_last_growth_us: i64, _now_us: i64) -> bool {
    todo!()
}

pub fn export_antigravity_rows(
    _steps: &[(i64, Vec<u8>)],
    _gen_metadata: &[(i64, Vec<u8>)],
    _last_row_idx: Option<i64>,
    _last_meta_idx: Option<i64>,
) -> AntigravityExport {
    todo!()
}

pub fn redact_trace_secrets(_input: &[u8]) -> Vec<u8> {
    todo!()
}

pub fn encode_chunk(_raw: &[u8]) -> std::io::Result<EncodedChunk> {
    todo!()
}

pub fn decode_chunk(_compressed: &[u8]) -> std::io::Result<Vec<u8>> {
    todo!()
}

pub fn blob_key(_machine_id: &str, _tool: Tool, _source_hash: &str, _seq: u64) -> String {
    todo!()
}

pub fn throttle_delay_us(_compressed_bytes_sent: u64, _elapsed_us: u64, _backfill: bool) -> u64 {
    todo!()
}

pub fn extract_trace_docs(_tool: Tool, _jsonl: &[u8]) -> Vec<TraceDoc> {
    todo!()
}
