mod antigravity;
mod chunking;
mod compression;
mod extraction;
mod upload;

pub use antigravity::{AntigravityExport, export_antigravity_rows};
pub use chunking::{
    CHUNK_TARGET_BYTES, ChunkSplit, MAX_LINE_BYTES, TAIL_FLUSH_IDLE_US, should_flush_tail,
    split_jsonl_chunks,
};
pub use compression::{EncodedChunk, decode_chunk, encode_chunk};
pub use extraction::{
    TOOL_OUTPUT_INDEX_BYTES, TraceDoc, TraceDocKind, extract_trace_docs, visit_trace_blocks,
};
pub use upload::{BACKFILL_BYTES_PER_SEC, blob_key, compute_source_hash, throttle_delay_us};

#[cfg(test)]
mod tests;

mod title;
pub use title::{ClaudeTitles, TitleUpdate, TraceTitle};
