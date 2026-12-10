use std::borrow::Cow;
use std::sync::LazyLock;

use jiff::Timestamp;
use regex::bytes::{Captures, Regex};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::model::{ParseWarning, Tool, hash_fields, sha256_hex};

pub const CHUNK_TARGET_BYTES: usize = 1_048_576;
pub const MAX_LINE_BYTES: usize = 16_777_216;
pub const TAIL_FLUSH_IDLE_US: i64 = 300_000_000;
pub const BACKFILL_BYTES_PER_SEC: u64 = 1_048_576;
pub const TOOL_OUTPUT_INDEX_BYTES: usize = 4_096;

const ZSTD_LEVEL: i32 = 3;
const REDACTED: &[u8] = b"[REDACTED]";
const MAX_PROTO_DEPTH: usize = 64;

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

impl TraceDocKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Prompt => "prompt",
            Self::Reply => "reply",
            Self::ToolCall => "tool_call",
            Self::ToolOutput => "tool_output",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "prompt" => Some(Self::Prompt),
            "reply" => Some(Self::Reply),
            "tool_call" => Some(Self::ToolCall),
            "tool_output" => Some(Self::ToolOutput),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TraceDoc {
    pub kind: TraceDocKind,
    pub timestamp_us: Option<i64>,
    pub text: String,
}

pub fn compute_source_hash(
    tool: Tool,
    source_path: &str,
    file_id: Option<&str>,
    generation_us: i64,
) -> String {
    hash_fields(&[
        tool.as_str(),
        source_path,
        file_id.unwrap_or(""),
        &generation_us.to_string(),
    ])
}

fn truncation_marker(line_len: usize) -> Vec<u8> {
    let mut marker = json!({ "tokonomi_truncated_line_bytes": line_len })
        .to_string()
        .into_bytes();
    marker.push(b'\n');
    marker
}

pub fn split_jsonl_chunks(pending: &[u8], flush_tail: bool) -> ChunkSplit {
    let mut chunks = Vec::new();
    let mut start = 0usize;
    let mut end = 0usize;
    while let Some(rel) = pending[end..].iter().position(|&b| b == b'\n') {
        let line_end = end + rel + 1;
        let line_len = line_end - end;
        if end == start && line_len > CHUNK_TARGET_BYTES {
            if line_len - 1 > MAX_LINE_BYTES {
                chunks.push(truncation_marker(line_len - 1));
            } else {
                chunks.push(pending[start..line_end].to_vec());
            }
            start = line_end;
            end = line_end;
            continue;
        }
        if end - start + line_len > CHUNK_TARGET_BYTES {
            chunks.push(pending[start..end].to_vec());
            start = end;
            continue;
        }
        end = line_end;
    }
    if end > start && (flush_tail || end - start >= CHUNK_TARGET_BYTES) {
        chunks.push(pending[start..end].to_vec());
        start = end;
    }
    ChunkSplit {
        chunks,
        consumed: u64::try_from(start).unwrap_or(u64::MAX),
    }
}

pub fn should_flush_tail(last_growth_us: i64, now_us: i64) -> bool {
    now_us.saturating_sub(last_growth_us) >= TAIL_FLUSH_IDLE_US
}

fn read_varint(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut result = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *buf.get(*pos)?;
        *pos += 1;
        result |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(result);
        }
    }
    None
}

fn read_fixed<const N: usize>(buf: &[u8], pos: &mut usize) -> Option<[u8; N]> {
    let bytes: [u8; N] = buf.get(*pos..*pos + N)?.try_into().ok()?;
    *pos += N;
    Some(bytes)
}

fn decode_proto_tree(buf: &[u8], depth: usize) -> Option<Map<String, Value>> {
    if depth > MAX_PROTO_DEPTH {
        return None;
    }
    let mut fields: Map<String, Value> = Map::new();
    let mut pos = 0;
    while pos < buf.len() {
        let tag = read_varint(buf, &mut pos)?;
        let field = tag >> 3;
        if field == 0 {
            return None;
        }
        let value = match tag & 7 {
            0 => json!(read_varint(buf, &mut pos)?),
            1 => json!(u64::from_le_bytes(read_fixed::<8>(buf, &mut pos)?)),
            5 => json!(u32::from_le_bytes(read_fixed::<4>(buf, &mut pos)?)),
            2 => {
                let len = usize::try_from(read_varint(buf, &mut pos)?).ok()?;
                let payload = buf.get(pos..pos.checked_add(len)?)?;
                pos += len;
                bytes_value(payload, depth)
            }
            _ => return None,
        };
        if let Value::Array(entries) = fields
            .entry(field.to_string())
            .or_insert_with(|| Value::Array(Vec::new()))
        {
            entries.push(value);
        }
    }
    Some(fields)
}

fn bytes_value(payload: &[u8], depth: usize) -> Value {
    if let Some(tree) = decode_proto_tree(payload, depth + 1) {
        return Value::Object(tree);
    }
    match std::str::from_utf8(payload) {
        Ok(s) => Value::String(s.to_owned()),
        Err(_) => json!({ "b64": base64_encode(payload) }),
    }
}

fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let n = group
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, b)| acc | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..4 {
            if i <= group.len() {
                let idx = usize::try_from((n >> (18 - 6 * i)) & 63).unwrap_or(0);
                out.push(char::from(ALPHABET[idx]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn export_rows(
    table: &str,
    rows: &[(i64, Vec<u8>)],
    after: Option<i64>,
    export: &mut AntigravityExport,
) -> Option<i64> {
    let mut last = after;
    let mut selected: Vec<&(i64, Vec<u8>)> = rows
        .iter()
        .filter(|(idx, _)| after.is_none_or(|a| *idx > a))
        .collect();
    selected.sort_by_key(|(idx, _)| *idx);
    for (idx, blob) in selected {
        let line = match decode_proto_tree(blob, 0) {
            Some(fields) => json!({ "table": table, "idx": idx, "fields": fields }),
            None => {
                export.warnings.push(ParseWarning {
                    line: None,
                    message: format!("antigravity {table} row {idx}: malformed protobuf"),
                });
                json!({ "table": table, "idx": idx, "b64": base64_encode(blob) })
            }
        };
        export.bytes.extend(line.to_string().into_bytes());
        export.bytes.push(b'\n');
        last = Some(last.map_or(*idx, |l| l.max(*idx)));
    }
    last
}

pub fn export_antigravity_rows(
    steps: &[(i64, Vec<u8>)],
    gen_metadata: &[(i64, Vec<u8>)],
    last_row_idx: Option<i64>,
    last_meta_idx: Option<i64>,
) -> AntigravityExport {
    let mut export = AntigravityExport::default();
    export.last_row_idx = export_rows("steps", steps, last_row_idx, &mut export);
    export.last_meta_idx = export_rows("gen_metadata", gen_metadata, last_meta_idx, &mut export);
    export
}

#[expect(clippy::expect_used, reason = "patterns are compile-time constants")]
fn pattern(re: &str) -> Regex {
    Regex::new(re).expect("valid redaction pattern")
}

static PEM_BLOCK: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"(?s-u)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?-----END [A-Z0-9 ]*PRIVATE KEY-----")
});

static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
    pattern(concat!(
        r"(?-u)(?:tkj|tks)_[A-Za-z0-9_-]+",
        r"|\bsk-ant-[A-Za-z0-9_-]{8,}",
        r"|\bsk-(?:proj-)?[A-Za-z0-9_-]{16,}",
        r"|\bAIza[0-9A-Za-z_-]{30,}",
        r"|\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}",
        r"|\bgithub_pat_[A-Za-z0-9_]{20,}",
        r"|\bxox[abprs]-[A-Za-z0-9-]{6,}",
        r"|\b(?:sk|rk)_live_[A-Za-z0-9]{8,}",
        r"|\b(?:AKIA|ASIA)[A-Z0-9]{16}\b",
    ))
});

static BEARER: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i-u)(\bBearer\s+)[A-Za-z0-9._~+/=-]{8,}"));

static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"(?i-u)(\b[A-Za-z0-9_]*(?:KEY|TOKEN|SECRET|PASSWORD)[A-Za-z0-9_]*=)(?:'[^'\n]*'|"[^"\n]*"|[^\s'"\\,;&|)]+)"#,
    )
});

fn quote_of(value: &[u8]) -> Option<u8> {
    match (value.first(), value.last()) {
        (Some(&q @ (b'\'' | b'"')), Some(&e)) if q == e && value.len() >= 2 => Some(q),
        _ => None,
    }
}

pub fn redact_trace_secrets(input: &[u8]) -> Vec<u8> {
    // A redaction can expose a new word boundary, so repeat until stable to stay idempotent.
    let mut current = redact_pass(input);
    for _ in 0..8 {
        let next = redact_pass(&current);
        if next == current {
            break;
        }
        current = next;
    }
    current
}

fn redact_pass(input: &[u8]) -> Vec<u8> {
    let out = PEM_BLOCK.replace_all(input, |c: &Captures<'_>| {
        let newlines = c[0].iter().filter(|b| **b == b'\n').count();
        let mut r = REDACTED.to_vec();
        r.extend(std::iter::repeat_n(b'\n', newlines));
        r
    });
    let out = TOKENS.replace_all(&out, REDACTED);
    let out = BEARER.replace_all(&out, |c: &Captures<'_>| [&c[1], REDACTED].concat());
    let out: Cow<'_, [u8]> = ASSIGNMENT.replace_all(&out, |c: &Captures<'_>| {
        let value = &c[0][c[1].len()..];
        match quote_of(value) {
            Some(q) => [&c[1], &[q][..], REDACTED, &[q][..]].concat(),
            None => [&c[1], REDACTED].concat(),
        }
    });
    out.into_owned()
}

pub fn encode_chunk(raw: &[u8]) -> std::io::Result<EncodedChunk> {
    let compressed = zstd::bulk::compress(&redact_trace_secrets(raw), ZSTD_LEVEL)?;
    let sha256 = sha256_hex(&compressed);
    Ok(EncodedChunk { compressed, sha256 })
}

pub fn decode_chunk(compressed: &[u8]) -> std::io::Result<Vec<u8>> {
    zstd::decode_all(compressed)
}

pub fn blob_key(machine_id: &str, tool: Tool, source_hash: &str, seq: u64) -> String {
    format!(
        "traces/{machine_id}/{}/{source_hash}/{seq:08}.zst",
        tool.as_str()
    )
}

pub fn throttle_delay_us(compressed_bytes_sent: u64, elapsed_us: u64, backfill: bool) -> u64 {
    if !backfill {
        return 0;
    }
    let needed = (u128::from(compressed_bytes_sent) * 1_000_000)
        .div_ceil(u128::from(BACKFILL_BYTES_PER_SEC));
    u64::try_from(needed.saturating_sub(u128::from(elapsed_us))).unwrap_or(u64::MAX)
}

fn timestamp_us(value: &Value) -> Option<i64> {
    value
        .get("timestamp")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<Timestamp>().ok())
        .map(|t| t.as_microsecond())
}

fn value_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .filter_map(|i| i.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn claude_docs(line: &Value, ts: Option<i64>, docs: &mut Vec<TraceDoc>) {
    let role_kind = match line.get("type").and_then(Value::as_str) {
        Some("user") => TraceDocKind::Prompt,
        Some("assistant") => TraceDocKind::Reply,
        _ => return,
    };
    let Some(content) = line.get("message").and_then(|m| m.get("content")) else {
        return;
    };
    let mut push = |kind, text: String| {
        if !text.is_empty() {
            docs.push(TraceDoc {
                kind,
                timestamp_us: ts,
                text,
            });
        }
    };
    match content {
        Value::String(s) => push(role_kind, s.clone()),
        Value::Array(items) => {
            for item in items {
                match item.get("type").and_then(Value::as_str) {
                    Some("text") => push(role_kind, value_text(&item["text"])),
                    Some("tool_use") => {
                        let name = item.get("name").and_then(Value::as_str).unwrap_or("");
                        let input = item.get("input").map(Value::to_string).unwrap_or_default();
                        push(TraceDocKind::ToolCall, format!("{name} {input}"));
                    }
                    Some("tool_result") => {
                        push(TraceDocKind::ToolOutput, value_text(&item["content"]));
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

fn codex_docs(line: &Value, ts: Option<i64>, docs: &mut Vec<TraceDoc>) {
    if line.get("type").and_then(Value::as_str) != Some("response_item") {
        return;
    }
    let Some(payload) = line.get("payload") else {
        return;
    };
    let doc = match payload.get("type").and_then(Value::as_str) {
        Some("message") => {
            let kind = match payload.get("role").and_then(Value::as_str) {
                Some("user") => TraceDocKind::Prompt,
                Some("assistant") => TraceDocKind::Reply,
                _ => return,
            };
            (kind, value_text(&payload["content"]))
        }
        Some("function_call") => {
            let name = payload.get("name").and_then(Value::as_str).unwrap_or("");
            let args = value_text(&payload["arguments"]);
            (TraceDocKind::ToolCall, format!("{name} {args}"))
        }
        Some("function_call_output") => (TraceDocKind::ToolOutput, value_text(&payload["output"])),
        _ => return,
    };
    if !doc.1.is_empty() {
        docs.push(TraceDoc {
            kind: doc.0,
            timestamp_us: ts,
            text: doc.1,
        });
    }
}

fn collect_strings(value: &Value, docs: &mut Vec<TraceDoc>) {
    match value {
        Value::String(s) if !s.is_empty() => docs.push(TraceDoc {
            kind: TraceDocKind::Reply,
            timestamp_us: None,
            text: s.clone(),
        }),
        Value::Array(items) => items.iter().for_each(|v| collect_strings(v, docs)),
        Value::Object(map) => map.values().for_each(|v| collect_strings(v, docs)),
        _ => {}
    }
}

pub fn extract_trace_docs(tool: Tool, jsonl: &[u8]) -> Vec<TraceDoc> {
    let mut docs = Vec::new();
    for raw in jsonl.split(|b| *b == b'\n') {
        let Ok(line) = serde_json::from_slice::<Value>(raw) else {
            continue;
        };
        match tool {
            Tool::ClaudeCode => claude_docs(&line, timestamp_us(&line), &mut docs),
            Tool::Codex => codex_docs(&line, timestamp_us(&line), &mut docs),
            Tool::Antigravity => {
                if line.get("table").and_then(Value::as_str) == Some("steps") {
                    if let Some(fields) = line.get("fields") {
                        collect_strings(fields, &mut docs);
                    }
                }
            }
        }
    }
    docs
}
