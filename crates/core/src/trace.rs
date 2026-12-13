mod antigravity;
mod chunking;
mod compression;
mod extraction;
mod redaction;
mod upload;

pub use antigravity::{AntigravityExport, export_antigravity_rows};
pub use chunking::{
    CHUNK_TARGET_BYTES, ChunkSplit, MAX_LINE_BYTES, TAIL_FLUSH_IDLE_US, should_flush_tail,
    split_jsonl_chunks,
};
pub use compression::{EncodedChunk, compress_redacted_chunk, decode_chunk, encode_chunk};
pub use extraction::{TOOL_OUTPUT_INDEX_BYTES, TraceDoc, TraceDocKind, extract_trace_docs};
pub use redaction::redact_trace_secrets;
pub use upload::{BACKFILL_BYTES_PER_SEC, blob_key, compute_source_hash, throttle_delay_us};

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::trace::antigravity::{MAX_PROTO_DEPTH, base64_encode, decode_proto_tree};

    fn nested(levels: usize) -> Vec<u8> {
        let mut msg = vec![0x08, 0x01];
        for _ in 1..levels {
            let len = u8::try_from(msg.len()).unwrap_or(0);
            let mut outer = if len < 0x80 {
                vec![0x0a, len]
            } else {
                vec![0x0a, len | 0x80, 0x01]
            };
            outer.extend(msg);
            msg = outer;
        }
        msg
    }

    fn depth_of(value: &Value) -> usize {
        match value {
            Value::Object(map) => 1 + map.values().map(depth_of).max().unwrap_or(0),
            Value::Array(items) => items.iter().map(depth_of).max().unwrap_or(0),
            _ => 0,
        }
    }

    #[test]
    fn lines_filling_exactly_one_mib_form_one_chunk() {
        let half = [vec![b'a'; CHUNK_TARGET_BYTES / 2 - 1], vec![b'\n']].concat();
        let pending = [half.clone(), half.clone(), b"tail\n".to_vec()].concat();
        let split = split_jsonl_chunks(&pending, false);
        assert_eq!(split.chunks, vec![[half.clone(), half].concat()]);
        assert_eq!(split.consumed, 1_048_576);
        assert_eq!(split_jsonl_chunks(b"", true), ChunkSplit::default());
        assert_eq!(split_jsonl_chunks(b"partial", true), ChunkSplit::default());
    }

    #[test]
    fn protobuf_tree_depth_is_capped() {
        let at_cap = decode_proto_tree(&nested(MAX_PROTO_DEPTH + 1), 0).map(Value::Object);
        assert_eq!(at_cap.as_ref().map(depth_of), Some(MAX_PROTO_DEPTH + 1));
        let over = decode_proto_tree(&nested(MAX_PROTO_DEPTH + 2), 0).map(Value::Object);
        assert_eq!(over.as_ref().map(depth_of), Some(MAX_PROTO_DEPTH + 1));
    }

    #[test]
    fn protobuf_tree_reads_consecutive_length_delimited_fields() {
        let mut blob = vec![0x12, 11];
        blob.extend(b"hello world");
        blob.extend([0x1a, 6]);
        blob.extend(b"second");
        blob.extend([0x20, 0x05]);
        assert_eq!(
            decode_proto_tree(&blob, 0).map(Value::Object),
            Some(json!({"2": ["hello world"], "3": ["second"], "4": [5]}))
        );
    }

    #[test]
    fn base64_matches_rfc4648_vectors() {
        for (input, want) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64_encode(input.as_bytes()), want);
        }
    }
}
