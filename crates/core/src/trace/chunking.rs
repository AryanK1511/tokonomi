use serde_json::json;

pub const CHUNK_TARGET_BYTES: usize = 1_048_576;

pub const MAX_LINE_BYTES: usize = 16_777_216;

pub const TAIL_FLUSH_IDLE_US: i64 = 300_000_000;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ChunkSplit {
    pub chunks: Vec<Vec<u8>>,
    pub consumed: u64,
}

fn truncation_marker(line_len: usize) -> Vec<u8> {
    let mut marker = json!({ "tokonomi_truncated_line_bytes": line_len })
        .to_string()
        .into_bytes();
    marker.push(b'\n');
    marker
}

fn emit_chunk(chunks: &mut Vec<Vec<u8>>, chunk: &[u8]) {
    let content_len = chunk.len() - 1;
    chunks.push(if content_len > MAX_LINE_BYTES {
        truncation_marker(content_len)
    } else {
        chunk.to_vec()
    });
}

pub fn split_jsonl_chunks(pending: &[u8], flush_tail: bool) -> ChunkSplit {
    let mut chunks = Vec::new();
    let mut start = 0usize;
    let mut group = 0usize;
    for line in pending.split_inclusive(|b| *b == b'\n') {
        if line.last() != Some(&b'\n') {
            break;
        }
        if group > 0 && group + line.len() > CHUNK_TARGET_BYTES {
            emit_chunk(&mut chunks, &pending[start..start + group]);
            start += group;
            group = 0;
        }
        group += line.len();
        if group >= CHUNK_TARGET_BYTES {
            emit_chunk(&mut chunks, &pending[start..start + group]);
            start += group;
            group = 0;
        }
    }
    if flush_tail && group > 0 {
        emit_chunk(&mut chunks, &pending[start..start + group]);
        start += group;
    }
    ChunkSplit {
        chunks,
        consumed: u64::try_from(start).unwrap_or(u64::MAX),
    }
}

pub fn should_flush_tail(last_growth_us: i64, now_us: i64) -> bool {
    now_us.saturating_sub(last_growth_us) >= TAIL_FLUSH_IDLE_US
}
