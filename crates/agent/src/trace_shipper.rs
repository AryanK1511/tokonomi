use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use base64::Engine as _;
use jiff::Timestamp;
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};
use thiserror::Error;
use tokonomi_core::model::{ParseWarning, Tool};

use crate::policy::{CollectionPolicy, TraceCursor, extract_policy_from_response};
use crate::redactor::{RedactorError, TraceRedactor};
use crate::transport::{HubTransport, TRACES_CHUNKS_PATH, TransportError, validate_hub_url};

pub const TARGET_CHUNK_BYTES: usize = 1_048_576;
pub const MAX_SINGLE_LINE_BYTES: usize = 16_777_216;
pub const ZSTD_COMPRESSION_LEVEL: i32 = 3;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ChunkBatch {
    pub chunks: Vec<Vec<u8>>,
    pub consumed_bytes: usize,
}

pub fn chunk_jsonl_bytes(bytes: &[u8], flush_tail: bool) -> ChunkBatch {
    let mut chunks: Vec<Vec<u8>> = Vec::new();
    let mut current: Vec<u8> = Vec::new();
    let mut consumed_bytes: usize = 0;

    for line in bytes.split_inclusive(|&b| b == b'\n') {
        if line.last() != Some(&b'\n') {
            break;
        }
        if !current.is_empty() && current.len() + line.len() > TARGET_CHUNK_BYTES {
            consumed_bytes += current.len();
            chunks.push(std::mem::take(&mut current));
        }
        let payload_len = line.len() - 1;
        if payload_len > MAX_SINGLE_LINE_BYTES {
            let marker = format!("{{\"tokonomi_truncated_line_bytes\":{payload_len}}}\n");
            chunks.push(marker.into_bytes());
            consumed_bytes += line.len();
            continue;
        }
        current.extend_from_slice(line);
        if current.len() >= TARGET_CHUNK_BYTES {
            consumed_bytes += current.len();
            chunks.push(std::mem::take(&mut current));
        }
    }

    if flush_tail && !current.is_empty() {
        consumed_bytes += current.len();
        chunks.push(current);
    }

    ChunkBatch {
        chunks,
        consumed_bytes,
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for b in digest {
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

pub fn compute_source_hash(
    tool: Tool,
    source_path: &str,
    file_id: Option<&str>,
    generation_us: i64,
) -> String {
    let tool_id = tool.as_str();
    let fid = file_id.unwrap_or("");
    let gen_str = generation_us.to_string();
    let mut payload =
        Vec::with_capacity(32 + tool_id.len() + source_path.len() + fid.len() + gen_str.len());
    for field in [tool_id, source_path, fid, &gen_str] {
        let len = u64::try_from(field.len()).unwrap_or(u64::MAX);
        payload.extend_from_slice(&len.to_be_bytes());
        payload.extend_from_slice(field.as_bytes());
    }
    sha256_hex(&payload)
}

pub fn resolve_trace_cursor(
    tool: Tool,
    source_path: &str,
    saved: Option<&TraceCursor>,
    current_file_id: Option<&str>,
    current_size: u64,
    now_us: i64,
) -> TraceCursor {
    let Some(prev) = saved else {
        return TraceCursor {
            source_path: source_path.to_owned(),
            file_id: current_file_id.map(str::to_owned),
            byte_offset: 0,
            last_step_idx: None,
            last_meta_idx: None,
            next_seq: 0,
            source_hash: compute_source_hash(tool, source_path, current_file_id, now_us),
        };
    };

    let file_id_changed = match (prev.file_id.as_deref(), current_file_id) {
        (Some(old), Some(cur)) => old != cur,
        _ => false,
    };
    let shrunk = current_size < prev.byte_offset;

    if file_id_changed || shrunk || prev.source_hash.is_empty() {
        TraceCursor {
            source_path: source_path.to_owned(),
            file_id: current_file_id.map(str::to_owned),
            byte_offset: 0,
            last_step_idx: None,
            last_meta_idx: None,
            next_seq: 0,
            source_hash: compute_source_hash(tool, source_path, current_file_id, now_us),
        }
    } else {
        TraceCursor {
            source_path: source_path.to_owned(),
            file_id: current_file_id
                .map(str::to_owned)
                .or_else(|| prev.file_id.clone()),
            byte_offset: prev.byte_offset,
            last_step_idx: prev.last_step_idx,
            last_meta_idx: prev.last_meta_idx,
            next_seq: prev.next_seq,
            source_hash: prev.source_hash.clone(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EncodedTraceChunk {
    pub compressed: Vec<u8>,
    pub sha256: String,
    pub uncompressed_bytes: usize,
}

#[derive(Debug, Error)]
pub enum TraceShipError {
    #[error(transparent)]
    Transport(#[from] TransportError),
    #[error(transparent)]
    Redactor(#[from] RedactorError),
    #[error("trace I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("trace SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("trace compression error: {0}")]
    Compression(String),
}

pub fn encode_trace_chunk(
    raw_bytes: &[u8],
    redactor: &TraceRedactor,
) -> Result<EncodedTraceChunk, TraceShipError> {
    let redacted = redactor.redact_bytes(raw_bytes);
    let compressed = zstd::bulk::compress(&redacted, ZSTD_COMPRESSION_LEVEL)
        .map_err(|err| TraceShipError::Compression(err.to_string()))?;
    let sha256 = sha256_hex(&compressed);
    Ok(EncodedTraceChunk {
        compressed,
        sha256,
        uncompressed_bytes: redacted.len(),
    })
}

#[derive(Clone, Debug)]
pub struct BackfillThrottle {
    bytes_per_sec: u64,
    last_refill: Instant,
    available_bytes: i128,
}

impl BackfillThrottle {
    pub fn new(bytes_per_sec: u64, start: Instant) -> Self {
        let rate = bytes_per_sec.max(1);
        Self {
            bytes_per_sec: rate,
            last_refill: start,
            available_bytes: i128::from(rate),
        }
    }

    pub fn set_rate(&mut self, bytes_per_sec: u64, now: Instant) {
        self.refill(now);
        let rate = bytes_per_sec.max(1);
        self.bytes_per_sec = rate;
        self.available_bytes = self.available_bytes.min(i128::from(rate));
    }

    fn refill(&mut self, now: Instant) {
        let elapsed_ns = now.saturating_duration_since(self.last_refill).as_nanos();
        let added = (elapsed_ns * u128::from(self.bytes_per_sec)) / 1_000_000_000;
        let added_i128 = i128::try_from(added).unwrap_or(i128::MAX);
        let cap = i128::from(self.bytes_per_sec);
        self.available_bytes = self.available_bytes.saturating_add(added_i128).min(cap);
        self.last_refill = now;
    }

    pub fn consume(
        &mut self,
        compressed_bytes: usize,
        is_backfill: bool,
        now: Instant,
    ) -> Duration {
        if !is_backfill || compressed_bytes == 0 {
            return Duration::ZERO;
        }

        self.refill(now);
        let cost = i128::try_from(compressed_bytes).unwrap_or(i128::MAX);
        self.available_bytes -= cost;
        if self.available_bytes >= 0 {
            Duration::ZERO
        } else {
            let deficit = u128::try_from(-self.available_bytes).unwrap_or(0);
            let rate = u128::from(self.bytes_per_sec);
            let wait_ns = (deficit * 1_000_000_000).div_ceil(rate);
            let secs = u64::try_from(wait_ns / 1_000_000_000).unwrap_or(u64::MAX);
            let sub_ns = u32::try_from(wait_ns % 1_000_000_000).unwrap_or(0);
            Duration::new(secs, sub_ns)
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AntigravityExportResult {
    pub jsonl_bytes: Vec<u8>,
    pub last_step_idx: Option<i64>,
    pub last_meta_idx: Option<i64>,
    pub warnings: Vec<ParseWarning>,
}

fn take_bytes<'a>(buf: &mut &'a [u8], n: usize, what: &str) -> Result<&'a [u8], String> {
    if buf.len() < n {
        return Err(format!("truncated protobuf {what}"));
    }
    let (head, tail) = buf.split_at(n);
    *buf = tail;
    Ok(head)
}

fn read_varint(buf: &mut &[u8]) -> Result<u64, String> {
    let mut result: u64 = 0;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = buf
            .split_first()
            .ok_or_else(|| "truncated protobuf varint".to_owned())?;
        *buf = rest;
        if shift == 63 && byte > 1 {
            return Err("protobuf varint overflow".to_owned());
        }
        result |= u64::from(byte & 0x7F) << shift;
        if (byte & 0x80) == 0 {
            return Ok(result);
        }
    }
    Err("unterminated protobuf varint".to_owned())
}

fn decode_protobuf_tree(buf: &[u8], depth: usize) -> Result<Map<String, Value>, String> {
    if depth > 16 {
        return Err("protobuf nesting limit exceeded".to_owned());
    }
    let mut rest = buf;
    let mut fields: BTreeMap<String, Vec<Value>> = BTreeMap::new();

    while !rest.is_empty() {
        let tag = read_varint(&mut rest)?;
        let field_num = tag >> 3;
        let wire_type = tag & 0x07;
        if field_num == 0 {
            return Err("invalid protobuf field number 0".to_owned());
        }
        let val = match wire_type {
            0 => Value::from(read_varint(&mut rest)?),
            1 => {
                let arr: [u8; 8] = take_bytes(&mut rest, 8, "fixed64")?
                    .try_into()
                    .map_err(|_| "invalid fixed64 slice".to_owned())?;
                Value::from(u64::from_le_bytes(arr))
            }
            2 => {
                let len = usize::try_from(read_varint(&mut rest)?)
                    .map_err(|_| "protobuf length out of bounds".to_owned())?;
                let slice = take_bytes(&mut rest, len, "length-delimited field")?;
                if slice.is_empty() {
                    Value::String(String::new())
                } else if is_printable_text(slice) {
                    bytes_to_json_leaf(slice)
                } else if let Ok(nested) = decode_protobuf_tree(slice, depth + 1) {
                    Value::Object(nested)
                } else {
                    bytes_to_json_leaf(slice)
                }
            }
            5 => {
                let arr: [u8; 4] = take_bytes(&mut rest, 4, "fixed32")?
                    .try_into()
                    .map_err(|_| "invalid fixed32 slice".to_owned())?;
                Value::from(u32::from_le_bytes(arr))
            }
            _ => return Err(format!("unsupported protobuf wire type {wire_type}")),
        };
        fields.entry(field_num.to_string()).or_default().push(val);
    }

    let mut map = Map::new();
    for (k, v) in fields {
        map.insert(k, Value::Array(v));
    }
    Ok(map)
}

fn is_printable_text(slice: &[u8]) -> bool {
    std::str::from_utf8(slice).is_ok_and(|s| {
        s.chars()
            .all(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
    })
}

fn bytes_to_json_leaf(slice: &[u8]) -> Value {
    match std::str::from_utf8(slice) {
        Ok(s) => Value::String(s.to_owned()),
        Err(_) => {
            let mut obj = Map::new();
            obj.insert(
                "b64".to_owned(),
                Value::String(base64::engine::general_purpose::STANDARD.encode(slice)),
            );
            Value::Object(obj)
        }
    }
}

fn table_has_column(conn: &Connection, table: &str, column: &str) -> Result<bool, rusqlite::Error> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn export_table_rows(
    conn: &Connection,
    table: &str,
    blob_col: &str,
    after_idx: Option<i64>,
    out: &mut Vec<u8>,
    warnings: &mut Vec<ParseWarning>,
) -> Result<Option<i64>, TraceShipError> {
    let mut highest = after_idx;
    let rows: Vec<(i64, Vec<u8>)> = match after_idx {
        Some(prev) => {
            let mut stmt = conn.prepare(&format!(
                "SELECT idx, {blob_col} FROM {table} WHERE idx > ?1 ORDER BY idx ASC"
            ))?;
            let mut collected = Vec::new();
            let iter = stmt.query_map(params![prev], |r| Ok((r.get(0)?, r.get(1)?)))?;
            for r in iter {
                collected.push(r?);
            }
            collected
        }
        None => {
            let mut stmt = conn.prepare(&format!(
                "SELECT idx, {blob_col} FROM {table} ORDER BY idx ASC"
            ))?;
            let mut collected = Vec::new();
            let iter = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            for r in iter {
                collected.push(r?);
            }
            collected
        }
    };

    for (idx, blob) in rows {
        highest = Some(highest.map_or(idx, |h| h.max(idx)));
        let line_obj = match decode_protobuf_tree(&blob, 0) {
            Ok(fields) => serde_json::json!({
                "table": table,
                "idx": idx,
                "fields": fields,
            }),
            Err(err) => {
                warnings.push(ParseWarning {
                    line: None,
                    message: format!("{table}[{idx}]: {err}"),
                });
                let b64 = base64::engine::general_purpose::STANDARD.encode(&blob);
                serde_json::json!({
                    "table": table,
                    "idx": idx,
                    "b64": b64,
                })
            }
        };
        if let Ok(mut serialized) = serde_json::to_vec(&line_obj) {
            serialized.push(b'\n');
            out.extend_from_slice(&serialized);
        }
    }

    Ok(highest)
}

pub fn export_antigravity_db_jsonl(
    db_path: &Path,
    last_step_idx: Option<i64>,
    last_meta_idx: Option<i64>,
) -> Result<AntigravityExportResult, TraceShipError> {
    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    conn.busy_timeout(Duration::from_millis(5_000))?;

    let mut out = Vec::new();
    let mut warnings = Vec::new();
    let mut new_step_idx = last_step_idx;
    let mut new_meta_idx = last_meta_idx;

    let step_col = if table_has_column(&conn, "steps", "data")? {
        Some("data")
    } else if table_has_column(&conn, "steps", "metadata")? {
        Some("metadata")
    } else {
        None
    };
    if let Some(col) = step_col {
        new_step_idx =
            export_table_rows(&conn, "steps", col, last_step_idx, &mut out, &mut warnings)?;
    }

    if table_has_column(&conn, "gen_metadata", "data")? {
        new_meta_idx = export_table_rows(
            &conn,
            "gen_metadata",
            "data",
            last_meta_idx,
            &mut out,
            &mut warnings,
        )?;
    }

    Ok(AntigravityExportResult {
        jsonl_bytes: out,
        last_step_idx: new_step_idx,
        last_meta_idx: new_meta_idx,
        warnings,
    })
}

fn file_identity(meta: &fs::Metadata) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        Some(format!("{}:{}", meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TraceShipOutcome {
    pub chunks_uploaded: u64,
    pub bytes_uploaded: u64,
    pub throttle_waits: Vec<Duration>,
    pub policy_updated: bool,
    pub revoked: bool,
    pub disabled_by_policy: bool,
    pub warnings: Vec<ParseWarning>,
}

#[derive(Clone, Debug)]
pub struct TraceShipper {
    hub_url: String,
    machine_id: String,
    machine_secret: String,
    policy: CollectionPolicy,
    revoked: bool,
    throttle: BackfillThrottle,
}

impl TraceShipper {
    pub fn new(
        hub_url: String,
        machine_id: String,
        machine_secret: String,
        allow_insecure_http: bool,
        policy: CollectionPolicy,
        start: Instant,
    ) -> Result<Self, TraceShipError> {
        let normalized_url = validate_hub_url(&hub_url, allow_insecure_http)?;
        let throttle = BackfillThrottle::new(policy.backfill_rate_limit_bytes_per_sec, start);
        Ok(Self {
            hub_url: normalized_url,
            machine_id,
            machine_secret,
            policy,
            revoked: false,
            throttle,
        })
    }

    pub fn policy(&self) -> &CollectionPolicy {
        &self.policy
    }

    pub fn apply_policy(&mut self, policy: CollectionPolicy, now: Instant) {
        self.throttle
            .set_rate(policy.backfill_rate_limit_bytes_per_sec, now);
        self.policy = policy;
    }

    pub fn is_revoked(&self) -> bool {
        self.revoked
    }

    fn build_redactor(&self) -> TraceRedactor {
        TraceRedactor::new(&self.policy.extra_patterns).unwrap_or_default()
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "shared upload helper carrying explicit cursor, metadata, and transport"
    )]
    fn upload_chunks(
        &mut self,
        tool: Tool,
        session_id: Option<&str>,
        cursor: &mut TraceCursor,
        chunks: &[Vec<u8>],
        is_backfill: bool,
        transport: &dyn HubTransport,
        now_mono: Instant,
        outcome: &mut TraceShipOutcome,
    ) -> Result<bool, TraceShipError> {
        let redactor = self.build_redactor();
        let endpoint = format!("{}{TRACES_CHUNKS_PATH}", self.hub_url);

        for raw_chunk in chunks {
            let encoded = encode_trace_chunk(raw_chunk, &redactor)?;
            let wait = self
                .throttle
                .consume(encoded.compressed.len(), is_backfill, now_mono);
            if !wait.is_zero() {
                outcome.throttle_waits.push(wait);
            }

            let seq_str = cursor.next_seq.to_string();
            let uncomp_str = encoded.uncompressed_bytes.to_string();
            let mut headers = vec![
                ("X-Tokonomi-Machine-Id", self.machine_id.as_str()),
                ("X-Tokonomi-Tool", tool.as_str()),
                ("X-Tokonomi-Source-Hash", cursor.source_hash.as_str()),
                ("X-Tokonomi-Seq", seq_str.as_str()),
                ("X-Tokonomi-Sha256", encoded.sha256.as_str()),
                ("X-Tokonomi-Uncompressed-Bytes", uncomp_str.as_str()),
            ];
            if let Some(sid) = session_id {
                headers.push(("X-Tokonomi-Session-Id", sid));
            }

            match transport.post_binary(
                &endpoint,
                Some(&self.machine_secret),
                "application/zstd",
                &headers,
                &encoded.compressed,
            ) {
                Ok(resp) if resp.status == 200 => {
                    cursor.next_seq = cursor.next_seq.saturating_add(1);
                    outcome.chunks_uploaded = outcome.chunks_uploaded.saturating_add(1);
                    outcome.bytes_uploaded = outcome.bytes_uploaded.saturating_add(
                        u64::try_from(encoded.compressed.len()).unwrap_or(u64::MAX),
                    );
                    if let Some(new_policy) = extract_policy_from_response(&resp.body) {
                        if new_policy != self.policy {
                            self.apply_policy(new_policy, now_mono);
                            outcome.policy_updated = true;
                        }
                    }
                }
                Ok(resp) if resp.status == 401 => {
                    self.revoked = true;
                    outcome.revoked = true;
                    return Ok(false);
                }
                Ok(_) | Err(_) => {
                    return Ok(false);
                }
            }
        }

        Ok(true)
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "explicit injectable clock, cursor, and transport boundaries for deterministic testing"
    )]
    pub fn ship_jsonl_file(
        &mut self,
        tool: Tool,
        path: &Path,
        session_id: Option<&str>,
        saved_cursor: Option<&TraceCursor>,
        is_backfill: bool,
        flush_tail: bool,
        transport: &dyn HubTransport,
        now_mono: Instant,
        now_wall: Timestamp,
    ) -> Result<(TraceCursor, TraceShipOutcome), TraceShipError> {
        let source_path = path.to_string_lossy().into_owned();
        let meta = fs::metadata(path)?;
        let size = meta.len();
        let file_id = file_identity(&meta);
        let mut cursor = resolve_trace_cursor(
            tool,
            &source_path,
            saved_cursor,
            file_id.as_deref(),
            size,
            now_wall.as_microsecond(),
        );

        let mut outcome = TraceShipOutcome::default();
        if self.revoked {
            outcome.revoked = true;
            return Ok((cursor, outcome));
        }
        if !self.policy.traces_enabled {
            outcome.disabled_by_policy = true;
            return Ok((cursor, outcome));
        }

        let all_bytes = fs::read(path)?;
        let start = usize::try_from(cursor.byte_offset)
            .unwrap_or(all_bytes.len())
            .min(all_bytes.len());
        let pending = &all_bytes[start..];
        let batch = chunk_jsonl_bytes(pending, flush_tail);
        if batch.chunks.is_empty() {
            return Ok((cursor, outcome));
        }

        let all_ok = self.upload_chunks(
            tool,
            session_id,
            &mut cursor,
            &batch.chunks,
            is_backfill,
            transport,
            now_mono,
            &mut outcome,
        )?;
        if all_ok {
            cursor.byte_offset = cursor
                .byte_offset
                .saturating_add(u64::try_from(batch.consumed_bytes).unwrap_or(u64::MAX));
        }
        Ok((cursor, outcome))
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "explicit injectable clock, cursor, and transport boundaries for deterministic testing"
    )]
    pub fn ship_antigravity_db(
        &mut self,
        db_path: &Path,
        session_id: Option<&str>,
        saved_cursor: Option<&TraceCursor>,
        is_backfill: bool,
        flush_tail: bool,
        transport: &dyn HubTransport,
        now_mono: Instant,
        now_wall: Timestamp,
    ) -> Result<(TraceCursor, TraceShipOutcome), TraceShipError> {
        let source_path = db_path.to_string_lossy().into_owned();
        let meta = fs::metadata(db_path)?;
        let file_id = file_identity(&meta);
        let mut cursor = resolve_trace_cursor(
            Tool::Antigravity,
            &source_path,
            saved_cursor,
            file_id.as_deref(),
            meta.len(),
            now_wall.as_microsecond(),
        );

        let mut outcome = TraceShipOutcome::default();
        if self.revoked {
            outcome.revoked = true;
            return Ok((cursor, outcome));
        }
        if !self.policy.traces_enabled {
            outcome.disabled_by_policy = true;
            return Ok((cursor, outcome));
        }

        let exported =
            export_antigravity_db_jsonl(db_path, cursor.last_step_idx, cursor.last_meta_idx)?;
        outcome.warnings = exported.warnings;
        if exported.jsonl_bytes.is_empty() {
            return Ok((cursor, outcome));
        }

        let batch = chunk_jsonl_bytes(&exported.jsonl_bytes, flush_tail);
        if batch.chunks.is_empty() {
            return Ok((cursor, outcome));
        }

        let all_ok = self.upload_chunks(
            Tool::Antigravity,
            session_id,
            &mut cursor,
            &batch.chunks,
            is_backfill,
            transport,
            now_mono,
            &mut outcome,
        )?;
        if all_ok {
            cursor.last_step_idx = exported.last_step_idx;
            cursor.last_meta_idx = exported.last_meta_idx;
        }
        Ok((cursor, outcome))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::HubResponse;
    use std::sync::Mutex;
    use tempfile::TempDir;

    struct QueueTransport(Mutex<Vec<Result<HubResponse, TransportError>>>);

    impl HubTransport for QueueTransport {
        fn post_json(
            &self,
            _url: &str,
            _bearer: Option<&str>,
            _json_body: &[u8],
        ) -> Result<HubResponse, TransportError> {
            Ok(HubResponse {
                status: 200,
                body: b"{}".to_vec(),
            })
        }

        fn post_binary(
            &self,
            _url: &str,
            _bearer: Option<&str>,
            _content_type: &str,
            _headers: &[(&str, &str)],
            _body: &[u8],
        ) -> Result<HubResponse, TransportError> {
            self.0
                .lock()
                .ok()
                .and_then(|mut v| {
                    if v.is_empty() {
                        None
                    } else {
                        Some(v.remove(0))
                    }
                })
                .unwrap_or_else(|| {
                    Ok(HubResponse {
                        status: 200,
                        body: b"{}".to_vec(),
                    })
                })
        }
    }

    #[test]
    fn chunker_flushes_preceding_buffer_before_large_and_oversized_lines() {
        let prefix = b"{\"small\":1}\n";
        let big_2m = format!("{}\n", "a".repeat(TARGET_CHUNK_BYTES + 10));
        let mut input = Vec::new();
        input.extend_from_slice(prefix);
        input.extend_from_slice(big_2m.as_bytes());
        let batch = chunk_jsonl_bytes(&input, false);
        assert_eq!(batch.chunks.len(), 2);
        assert_eq!(batch.chunks[0], prefix);
        assert_eq!(batch.chunks[1], big_2m.as_bytes());
        assert_eq!(batch.consumed_bytes, input.len());

        let mut over = Vec::new();
        over.extend_from_slice(prefix);
        over.extend(std::iter::repeat_n(b'z', MAX_SINGLE_LINE_BYTES + 5));
        over.push(b'\n');
        let batch2 = chunk_jsonl_bytes(&over, false);
        assert_eq!(batch2.chunks.len(), 2);
        assert_eq!(batch2.chunks[0], prefix);
        assert_eq!(batch2.consumed_bytes, over.len());
    }

    #[test]
    fn protobuf_tree_handles_all_wire_types_and_errors() -> Result<(), Box<dyn std::error::Error>> {
        // varint (f1=42), fixed64 (f2=99), fixed32 (f3=7), bytes utf8 (f4="hi"), bytes empty (f5=""), bytes non-utf8 (f6=0xFF)
        let mut buf = Vec::new();
        buf.push(1 << 3);
        buf.push(42);
        buf.push((2 << 3) | 1);
        buf.extend_from_slice(&99u64.to_le_bytes());
        buf.push((3 << 3) | 5);
        buf.extend_from_slice(&7u32.to_le_bytes());
        buf.push((4 << 3) | 2);
        buf.push(2);
        buf.extend_from_slice(b"hi");
        buf.push((5 << 3) | 2);
        buf.push(0);
        buf.push((6 << 3) | 2);
        buf.push(1);
        buf.push(0xFF);

        let tree = decode_protobuf_tree(&buf, 0).map_err(|e| format!("unexpected err: {e}"))?;
        assert_eq!(tree["1"][0], Value::from(42));
        assert_eq!(tree["2"][0], Value::from(99));
        assert_eq!(tree["3"][0], Value::from(7));
        assert_eq!(tree["4"][0], Value::from("hi"));
        assert_eq!(tree["5"][0], Value::from(""));
        assert!(tree["6"][0].get("b64").is_some());

        assert!(decode_protobuf_tree(&[0], 0).is_err()); // field 0
        assert!(decode_protobuf_tree(&[(1 << 3) | 3], 0).is_err()); // unsupported wire type 3
        assert!(decode_protobuf_tree(&[(1 << 3) | 1, 1, 2], 0).is_err()); // truncated fixed64
        assert!(decode_protobuf_tree(&[(1 << 3) | 5, 1, 2], 0).is_err()); // truncated fixed32
        assert!(decode_protobuf_tree(&buf, 17).is_err()); // depth limit
        Ok(())
    }

    #[test]
    fn throttle_set_rate_and_ship_antigravity_db_paths() -> Result<(), Box<dyn std::error::Error>> {
        let t0 = Instant::now();
        let mut throttle = BackfillThrottle::new(1_000_000, t0);
        assert_eq!(throttle.consume(0, true, t0), Duration::ZERO);
        throttle.set_rate(100_000, t0);
        let w = throttle.consume(200_000, true, t0);
        assert!(w >= Duration::from_millis(950));

        let dir = TempDir::new()?;
        let db_path = dir.path().join("ag.db");
        {
            let conn = Connection::open(&db_path)?;
            conn.execute_batch("CREATE TABLE steps (idx INTEGER PRIMARY KEY, data BLOB);")?;
            let blob = vec![(1 << 3) | 2, 5, b'h', b'e', b'l', b'l', b'o'];
            conn.execute("INSERT INTO steps (idx, data) VALUES (1, ?1)", (&blob,))?;
        }

        let transport = QueueTransport(Mutex::new(vec![
            Ok(HubResponse {
                status: 500,
                body: b"err".to_vec(),
            }),
            Ok(HubResponse {
                status: 200,
                body: br#"{"collection_policy":{"traces_enabled":false,"backfill_rate_limit_bytes_per_sec":500000}}"#
                    .to_vec(),
            }),
        ]));
        let mut shipper = TraceShipper::new(
            "https://hub.example.com".to_owned(),
            "m_1".to_owned(),
            "tks_1".to_owned(),
            false,
            CollectionPolicy::default(),
            t0,
        )?;
        let wall = Timestamp::from_second(1_796_800_000).unwrap_or(Timestamp::UNIX_EPOCH);

        // 500 -> does not advance last_step_idx
        let (c1, out1) = shipper.ship_antigravity_db(
            &db_path,
            Some("s1"),
            None,
            true,
            true,
            &transport,
            t0,
            wall,
        )?;
        assert_eq!(out1.chunks_uploaded, 0);
        assert_eq!(c1.last_step_idx, None);

        // 200 -> advances last_step_idx and applies policy
        let (c2, out2) = shipper.ship_antigravity_db(
            &db_path,
            Some("s1"),
            Some(&c1),
            true,
            true,
            &transport,
            t0 + Duration::from_secs(1),
            wall,
        )?;
        assert_eq!(out2.chunks_uploaded, 1);
        assert!(out2.policy_updated);
        assert_eq!(c2.last_step_idx, Some(1));
        assert!(!shipper.policy().traces_enabled);

        // Now disabled by policy -> skips
        let (_c3, out3) = shipper.ship_antigravity_db(
            &db_path,
            Some("s1"),
            Some(&c2),
            false,
            true,
            &transport,
            t0 + Duration::from_secs(2),
            wall,
        )?;
        assert!(out3.disabled_by_policy);
        Ok(())
    }

    #[test]
    fn chunker_boundaries_at_exact_limits() {
        let mut exact = vec![b'q'; MAX_SINGLE_LINE_BYTES];
        exact.push(b'\n');
        let batch = chunk_jsonl_bytes(&exact, false);
        assert_eq!(batch.chunks, vec![exact.clone()]);
        assert_eq!(batch.consumed_bytes, exact.len());

        let first = b"{\"a\":1}\n".to_vec();
        let mut second = vec![b'b'; TARGET_CHUNK_BYTES - first.len() - 1];
        second.push(b'\n');
        let mut input = first.clone();
        input.extend_from_slice(&second);
        input.extend_from_slice(b"partial");
        let batch = chunk_jsonl_bytes(&input, true);
        assert_eq!(batch.chunks, vec![input[..TARGET_CHUNK_BYTES].to_vec()]);
        assert_eq!(batch.consumed_bytes, TARGET_CHUNK_BYTES);
    }

    #[test]
    fn cursor_kept_when_size_equals_offset() {
        let fresh = resolve_trace_cursor(Tool::ClaudeCode, "/p", None, Some("1:2"), 10, 5);
        let saved = TraceCursor {
            byte_offset: 10,
            ..fresh.clone()
        };
        let kept = resolve_trace_cursor(Tool::ClaudeCode, "/p", Some(&saved), Some("1:2"), 10, 6);
        assert_eq!(kept.byte_offset, 10);
        assert_eq!(kept.source_hash, fresh.source_hash);
    }

    #[test]
    fn throttle_refills_proportionally_to_elapsed_time() {
        let t0 = Instant::now();
        let mut throttle = BackfillThrottle::new(1_000, t0);
        assert_eq!(throttle.consume(1_000, true, t0), Duration::ZERO);
        assert_eq!(
            throttle.consume(500, true, t0 + Duration::from_millis(250)),
            Duration::from_millis(250)
        );
    }

    #[test]
    fn varint_multibyte_overflow_and_nesting_depth() -> Result<(), Box<dyn std::error::Error>> {
        let tree = decode_protobuf_tree(&[0x08, 0xAC, 0x02], 0)?;
        assert_eq!(tree["1"][0], Value::from(300));

        let mut max_ok = vec![0x08];
        max_ok.extend_from_slice(&[0x80; 9]);
        max_ok.push(0x01);
        assert_eq!(
            decode_protobuf_tree(&max_ok, 0)?["1"][0],
            Value::from(1u64 << 63)
        );
        let mut overflow = max_ok.clone();
        if let Some(last) = overflow.last_mut() {
            *last = 0x02;
        }
        assert!(decode_protobuf_tree(&overflow, 0).is_err());

        assert!(decode_protobuf_tree(&[0x08, 0x01], 16).is_ok());

        let mut nested = vec![0x08, 0x01];
        for _ in 0..20 {
            let mut wrapped = vec![0x12, u8::try_from(nested.len())?];
            wrapped.extend_from_slice(&nested);
            nested = wrapped;
        }
        let deep = decode_protobuf_tree(&nested, 0)?;
        assert!(deep["2"][0].is_object());
        assert!(!serde_json::to_string(&deep)?.contains("{\"1\":[1]}"));
        Ok(())
    }

    #[test]
    fn file_identity_distinguishes_files() -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        fs::write(&a, "x")?;
        fs::write(&b, "x")?;
        let id_a = file_identity(&fs::metadata(&a)?);
        assert_eq!(id_a, file_identity(&fs::metadata(&a)?));
        assert_ne!(id_a, file_identity(&fs::metadata(&b)?));
        Ok(())
    }

    struct CaptureTransport(Mutex<Vec<Vec<u8>>>);

    impl HubTransport for CaptureTransport {
        fn post_json(
            &self,
            _url: &str,
            _bearer: Option<&str>,
            _json_body: &[u8],
        ) -> Result<HubResponse, TransportError> {
            Err(TransportError::RequestFailed("unused".to_owned()))
        }

        fn post_binary(
            &self,
            _url: &str,
            _bearer: Option<&str>,
            _content_type: &str,
            _headers: &[(&str, &str)],
            body: &[u8],
        ) -> Result<HubResponse, TransportError> {
            if let Ok(mut bodies) = self.0.lock() {
                bodies.push(body.to_vec());
            }
            Ok(HubResponse {
                status: 200,
                body: b"{}".to_vec(),
            })
        }
    }

    #[test]
    fn live_ship_applies_policy_extra_patterns_without_throttle_waits()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let path = dir.path().join("s.jsonl");
        fs::write(&path, "{\"msg\":\"FOO_123\"}\n")?;
        let policy = CollectionPolicy {
            extra_patterns: vec!["FOO_[0-9]+".to_owned()],
            backfill_rate_limit_bytes_per_sec: 1,
            ..CollectionPolicy::default()
        };
        let t0 = Instant::now();
        let mut shipper = TraceShipper::new(
            "https://hub.example.com".to_owned(),
            "m_1".to_owned(),
            "tks_1".to_owned(),
            false,
            policy,
            t0,
        )?;
        assert!(!shipper.is_revoked());
        let transport = CaptureTransport(Mutex::new(Vec::new()));
        let (_cursor, outcome) = shipper.ship_jsonl_file(
            Tool::ClaudeCode,
            &path,
            None,
            None,
            false,
            true,
            &transport,
            t0,
            Timestamp::UNIX_EPOCH,
        )?;
        assert_eq!(outcome.chunks_uploaded, 1);
        assert!(outcome.throttle_waits.is_empty());
        let bodies = transport.0.lock().map_err(|e| e.to_string())?.clone();
        let plain = String::from_utf8(zstd::stream::decode_all(bodies[0].as_slice())?)?;
        assert!(!plain.contains("FOO_123"));
        assert!(plain.contains(crate::redactor::REDACTED_MARKER));
        Ok(())
    }
}
