use crate::model::sha256_hex;

use super::redaction::redact_trace_secrets;

const ZSTD_LEVEL: i32 = 3;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EncodedChunk {
    pub compressed: Vec<u8>,
    pub sha256: String,
}

pub fn encode_chunk(raw: &[u8]) -> std::io::Result<EncodedChunk> {
    let compressed = zstd::bulk::compress(&redact_trace_secrets(raw), ZSTD_LEVEL)?;
    let sha256 = sha256_hex(&compressed);
    Ok(EncodedChunk { compressed, sha256 })
}

pub fn compress_redacted_chunk(redacted: &[u8]) -> std::io::Result<EncodedChunk> {
    let compressed = zstd::bulk::compress(redacted, ZSTD_LEVEL)?;
    let sha256 = sha256_hex(&compressed);
    Ok(EncodedChunk { compressed, sha256 })
}

pub fn decode_chunk(compressed: &[u8]) -> std::io::Result<Vec<u8>> {
    zstd::decode_all(compressed)
}
