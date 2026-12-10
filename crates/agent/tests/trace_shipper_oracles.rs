use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use proptest::prelude::*;
use rusqlite::Connection;
use tempfile::TempDir;
use tokonomi_agent::policy::CollectionPolicy;
use tokonomi_agent::redactor::{REDACTED_MARKER, TraceRedactor};
use tokonomi_agent::trace_shipper::{
    BackfillThrottle, MAX_SINGLE_LINE_BYTES, TARGET_CHUNK_BYTES, TraceShipper, chunk_jsonl_bytes,
    compute_source_hash, encode_trace_chunk, export_antigravity_db_jsonl, resolve_trace_cursor,
};
use tokonomi_agent::transport::{HubResponse, HubTransport, TRACES_CHUNKS_PATH, TransportError};
use tokonomi_core::model::Tool;

#[derive(Clone, Debug)]
struct RecordedBinaryPost {
    url: String,
    bearer: Option<String>,
    content_type: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

struct MockTraceTransport {
    responses: Mutex<VecDeque<Result<HubResponse, TransportError>>>,
    posts: Mutex<Vec<RecordedBinaryPost>>,
}

impl MockTraceTransport {
    fn with_responses(resps: Vec<Result<HubResponse, TransportError>>) -> Self {
        Self {
            responses: Mutex::new(VecDeque::from(resps)),
            posts: Mutex::new(Vec::new()),
        }
    }

    fn posts(&self) -> Vec<RecordedBinaryPost> {
        self.posts.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

impl HubTransport for MockTraceTransport {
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
        url: &str,
        bearer: Option<&str>,
        content_type: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<HubResponse, TransportError> {
        let hdr_map: BTreeMap<String, String> = headers
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        if let Ok(mut posts) = self.posts.lock() {
            posts.push(RecordedBinaryPost {
                url: url.to_owned(),
                bearer: bearer.map(str::to_owned),
                content_type: content_type.to_owned(),
                headers: hdr_map,
                body: body.to_vec(),
            });
        }
        self.responses
            .lock()
            .ok()
            .and_then(|mut q| q.pop_front())
            .unwrap_or_else(|| {
                Ok(HubResponse {
                    status: 200,
                    body: b"{}".to_vec(),
                })
            })
    }
}

fn push_varint(buf: &mut Vec<u8>, mut val: u64) {
    loop {
        let mut byte = (val & 0x7F) as u8;
        val >>= 7;
        if val != 0 {
            byte |= 0x80;
        }
        buf.push(byte);
        if val == 0 {
            break;
        }
    }
}

fn push_bytes_field(buf: &mut Vec<u8>, field_num: u64, payload: &[u8]) {
    push_varint(buf, (field_num << 3) | 2);
    push_varint(buf, payload.len() as u64);
    buf.extend_from_slice(payload);
}

// Covers: R-AGNT-19
#[test]
fn chunker_splits_on_newlines_respects_1mb_target_and_16mb_single_line_cap() {
    // 1. Multiple ~400 KiB lines -> splits strictly on newline boundary <= 1 MiB, partial tail untouched
    let line_400k = format!("{{\"msg\":\"{}\"}}\n", "a".repeat(400_000));
    let mut buf = Vec::new();
    buf.extend_from_slice(line_400k.as_bytes());
    buf.extend_from_slice(line_400k.as_bytes());
    buf.extend_from_slice(line_400k.as_bytes());
    buf.extend_from_slice(b"{\"incomplete\":true");

    let batch = chunk_jsonl_bytes(&buf, false);
    assert_eq!(batch.chunks.len(), 1);
    assert_eq!(batch.chunks[0].len(), line_400k.len() * 2);
    assert!(batch.chunks[0].ends_with(b"\n"));
    assert_eq!(batch.consumed_bytes, line_400k.len() * 2);

    let flushed = chunk_jsonl_bytes(&buf, true);
    assert_eq!(flushed.chunks.len(), 2);
    assert_eq!(flushed.chunks[0].len(), line_400k.len() * 2);
    assert_eq!(flushed.chunks[1].len(), line_400k.len());
    assert_eq!(flushed.consumed_bytes, line_400k.len() * 3);

    // 2. Single line > 1 MiB and <= 16 MiB emitted alone
    let line_2m = format!("{{\"big\":\"{}\"}}\n", "b".repeat(2_000_000));
    let batch_2m = chunk_jsonl_bytes(line_2m.as_bytes(), false);
    assert_eq!(batch_2m.chunks.len(), 1);
    assert_eq!(batch_2m.chunks[0], line_2m.as_bytes());
    assert_eq!(batch_2m.consumed_bytes, line_2m.len());

    // 3. Single line > 16 MiB replaced with oversized marker while consuming original line
    let oversize_payload_len = MAX_SINGLE_LINE_BYTES + 123;
    let mut oversize = vec![b'x'; oversize_payload_len];
    oversize.push(b'\n');
    let batch_over = chunk_jsonl_bytes(&oversize, false);
    assert_eq!(batch_over.chunks.len(), 1);
    let expected_marker = format!("{{\"tokonomi_truncated_line_bytes\":{oversize_payload_len}}}\n");
    assert_eq!(batch_over.chunks[0], expected_marker.as_bytes());
    assert_eq!(batch_over.consumed_bytes, oversize.len());
}

// Covers: R-AGNT-19
proptest! {
    #[test]
    fn chunker_never_splits_mid_line_and_never_consumes_trailing_partial(
        lines in prop::collection::vec("[a-z0-9]{1,80}", 1..40),
        trailing in "[a-z0-9]{0,20}",
        flush_tail in any::<bool>(),
    ) {
        let mut raw = String::new();
        for l in &lines {
            raw.push_str(l);
            raw.push('\n');
        }
        let complete_len = raw.len();
        raw.push_str(&trailing);

        let batch = chunk_jsonl_bytes(raw.as_bytes(), flush_tail);
        prop_assert!(batch.consumed_bytes <= complete_len);
        let mut reassembled = Vec::new();
        for c in &batch.chunks {
            prop_assert!(c.ends_with(b"\n"));
            prop_assert!(c.len() <= TARGET_CHUNK_BYTES);
            reassembled.extend_from_slice(c);
        }
        prop_assert_eq!(reassembled.len(), batch.consumed_bytes);
        prop_assert_eq!(&raw.as_bytes()[..batch.consumed_bytes], reassembled.as_slice());
    }
}

// Covers: R-AGNT-20
#[test]
fn antigravity_sqlite_exporter_exports_steps_and_gen_metadata_incrementally_with_b64_fallback()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let db_path = dir.path().join("conv-trace.db");

    let mut step1 = Vec::new();
    push_bytes_field(&mut step1, 1, b"hello from step 1");
    let mut meta1 = Vec::new();
    push_bytes_field(&mut meta1, 19, b"gemini-4-neon");
    let corrupt_blob = vec![
        0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    ];

    {
        let conn = Connection::open(&db_path)?;
        conn.execute_batch(
            "CREATE TABLE steps (idx INTEGER PRIMARY KEY, metadata BLOB);
             CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB);",
        )?;
        conn.execute(
            "INSERT INTO steps (idx, metadata) VALUES (1, ?1)",
            (&step1,),
        )?;
        conn.execute(
            "INSERT INTO steps (idx, metadata) VALUES (2, ?1)",
            (&corrupt_blob,),
        )?;
        conn.execute(
            "INSERT INTO gen_metadata (idx, data) VALUES (0, ?1)",
            (&meta1,),
        )?;
    }

    let first = export_antigravity_db_jsonl(&db_path, None, None)?;
    assert_eq!(first.last_step_idx, Some(2));
    assert_eq!(first.last_meta_idx, Some(0));
    assert_eq!(first.warnings.len(), 1);

    let text = String::from_utf8(first.jsonl_bytes)?;
    let rows: Vec<serde_json::Value> = text
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["table"], "steps");
    assert_eq!(rows[0]["idx"], 1);
    assert!(rows[0].get("fields").is_some());
    assert_eq!(rows[1]["table"], "steps");
    assert_eq!(rows[1]["idx"], 2);
    assert!(
        rows[1]
            .get("b64")
            .and_then(serde_json::Value::as_str)
            .is_some()
    );
    assert_eq!(rows[2]["table"], "gen_metadata");
    assert_eq!(rows[2]["idx"], 0);

    // Incremental export with no new rows returns empty
    let second = export_antigravity_db_jsonl(&db_path, first.last_step_idx, first.last_meta_idx)?;
    assert!(second.jsonl_bytes.is_empty());

    // Add one new step -> only that row is exported
    let mut step3 = Vec::new();
    push_bytes_field(&mut step3, 1, b"new step 3");
    {
        let conn = Connection::open(&db_path)?;
        conn.execute(
            "INSERT INTO steps (idx, metadata) VALUES (3, ?1)",
            (&step3,),
        )?;
    }
    let third = export_antigravity_db_jsonl(&db_path, first.last_step_idx, first.last_meta_idx)?;
    assert_eq!(third.last_step_idx, Some(3));
    assert_eq!(third.last_meta_idx, Some(0));
    let third_text = String::from_utf8(third.jsonl_bytes)?;
    assert_eq!(third_text.lines().count(), 1);
    assert!(third_text.contains("new step 3"));
    Ok(())
}

// Covers: R-AGNT-21
#[test]
fn trace_redactor_scrubs_all_secret_layers_and_extra_patterns()
-> Result<(), Box<dyn std::error::Error>> {
    let redactor = TraceRedactor::new(&["ACME_CUSTOM_[0-9]{6}".to_owned()])?;
    let sample = concat!(
        "join=tkj_AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-abc\n",
        "sec=tks_0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ_-abcde\n",
        "anth=sk-ant-api03-abcdef1234567890\n",
        "oai=sk-proj-1234567890abcdef and sk-liveopenaikey12345678\n",
        "goog=AIzaSyDaGmWKa4JsXZ-HjGw7ISLn_3namBGewQe\n",
        "gh=ghp_1234567890abcdef1234567890 and github_pat_11ABCDEF0123456789\n",
        "slack=xoxb-123456-789012-abcdef and xoxp-999-888-xyz\n",
        "stripe=sk_live_51H1234567890 and rk_live_9876543210\n",
        "aws=AKIAIOSFODNN7EXAMPLE and ASIAIOSFODNN7EXAMPLE\n",
        "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.payload.sig\n",
        "Authorization: Basic dXNlcjpwYXNz\n",
        "url=https://deploy:myS3cr3tPass@git.example.com/org/repo.git\n",
        "export DB_PASSWORD=\"hunter2_secret\"\n",
        "MY_API_TOKEN=super_secret_tok_99\n",
        "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEAsecretkeybytes\n-----END RSA PRIVATE KEY-----\n",
        "custom=ACME_CUSTOM_123456\n",
        "safe_line=hello world 42\n"
    );

    let redacted = redactor.redact_str(sample);
    assert_eq!(redacted.matches('\n').count(), sample.matches('\n').count());

    for leak in [
        "tkj_AbCdEf",
        "tks_012345",
        "sk-ant-api03",
        "sk-proj-123456",
        "sk-liveopenaikey",
        "AIzaSyDaGm",
        "ghp_123456",
        "github_pat_11AB",
        "xoxb-123456",
        "xoxp-999",
        "sk_live_51H",
        "rk_live_9876",
        "AKIAIOSFODNN7EXAMPLE",
        "ASIAIOSFODNN7EXAMPLE",
        "eyJhbGciOiJIUzI1NiJ9",
        "dXNlcjpwYXNz",
        "myS3cr3tPass",
        "hunter2_secret",
        "super_secret_tok_99",
        "MIIEowIBAAKCAQEAsecretkeybytes",
        "ACME_CUSTOM_123456",
    ] {
        assert!(
            !redacted.contains(leak),
            "secret `{leak}` leaked into redacted output:\n{redacted}"
        );
    }
    assert!(redacted.contains(REDACTED_MARKER));
    assert!(redacted.contains("safe_line=hello world 42"));
    assert!(redacted.contains("https://deploy:[REDACTED]@git.example.com/org/repo.git"));
    // Idempotent
    assert_eq!(redactor.redact_str(&redacted), redacted);
    Ok(())
}

// Covers: R-AGNT-21
proptest! {
    #[test]
    fn redactor_is_idempotent_and_preserves_newline_count(
        lines in prop::collection::vec("[a-zA-Z0-9_=:/ -]{0,40}", 0..20),
        tok in "[A-Za-z0-9_-]{12,30}",
    ) {
        let mut input = lines.join("\n");
        input.push_str(&format!("\ntks_{tok}\nMY_SECRET={tok}\n"));
        let redactor = TraceRedactor::with_defaults();
        let once = redactor.redact_str(&input);
        let twice = redactor.redact_str(&once);
        prop_assert_eq!(once.matches('\n').count(), input.matches('\n').count());
        prop_assert_eq!(once, twice);
    }
}

// Covers: R-AGNT-22
#[test]
fn trace_chunk_encoding_redacts_before_zstd_level_3_and_hashes_compressed_bytes()
-> Result<(), Box<dyn std::error::Error>> {
    let redactor = TraceRedactor::with_defaults();
    let raw = b"{\"text\":\"my key is sk-ant-secret1234567890 and tks_abc123456789\"}\n";
    let encoded = encode_trace_chunk(raw, &redactor)?;

    assert_eq!(encoded.sha256.len(), 64);
    assert!(
        encoded
            .sha256
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    );

    let decompressed = zstd::stream::decode_all(encoded.compressed.as_slice())?;
    let expected_redacted = redactor.redact_bytes(raw);
    assert_eq!(decompressed, expected_redacted);
    assert!(!String::from_utf8_lossy(&decompressed).contains("sk-ant-secret1234567890"));
    assert!(!String::from_utf8_lossy(&decompressed).contains("tks_abc123456789"));
    assert_eq!(encoded.uncompressed_bytes, expected_redacted.len());
    Ok(())
}

// Covers: R-AGNT-23
#[test]
fn backfill_throttle_caps_backfill_at_1mb_per_sec_and_leaves_live_unthrottled() {
    let t0 = Instant::now();
    let mut throttle = BackfillThrottle::new(1_048_576, t0);

    // Live chunks always zero delay and do not drain backfill bucket
    assert_eq!(throttle.consume(500_000, false, t0), Duration::ZERO);
    assert_eq!(throttle.consume(2_000_000, false, t0), Duration::ZERO);

    // First 1 MiB backfill chunk fits within initial burst
    assert_eq!(throttle.consume(1_048_576, true, t0), Duration::ZERO);
    // Second immediate 1 MiB backfill chunk must wait ~1 second
    let wait = throttle.consume(1_048_576, true, t0);
    assert!(
        wait >= Duration::from_millis(950) && wait <= Duration::from_millis(1_050),
        "expected ~1s wait, got {wait:?}"
    );
    // After advancing time by 2s, burst refills and live remains zero
    assert_eq!(
        throttle.consume(524_288, false, t0 + Duration::from_secs(2)),
        Duration::ZERO
    );
}

// Covers: R-AGNT-23
proptest! {
    #[test]
    fn backfill_throttle_enforces_sustained_rate_cap(
        chunk_sizes in prop::collection::vec(65_536usize..1_500_000usize, 2..8),
    ) {
        let rate = 1_048_576u64;
        let t0 = Instant::now();
        let mut throttle = BackfillThrottle::new(rate, t0);
        let mut now = t0;
        let mut total_bytes: u128 = 0;

        for sz in chunk_sizes {
            let wait = throttle.consume(sz, true, now);
            now += wait;
            total_bytes += sz as u128;
        }
        let elapsed_ms = now.saturating_duration_since(t0).as_millis();
        // Total sent minus initial 1 MiB burst cannot exceed rate * elapsed
        let allowed = u128::from(rate) + (u128::from(rate) * elapsed_ms) / 1_000 + 2_048;
        prop_assert!(total_bytes <= allowed, "sent {total_bytes} > allowed {allowed} in {elapsed_ms}ms");
    }
}

// Covers: R-AGNT-24, R-AGNT-25
#[test]
fn trace_shipper_uploads_with_metadata_rotates_on_truncation_stops_on_401_and_honors_policy()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let log_path = dir.path().join("sess-1.jsonl");
    std::fs::write(
        &log_path,
        "{\"type\":\"user\",\"text\":\"token tkj_secret1234567890\"}\n",
    )?;

    let transport = MockTraceTransport::with_responses(vec![
        Ok(HubResponse {
            status: 200,
            body: b"{}".to_vec(),
        }),
        Ok(HubResponse {
            status: 200,
            body: b"{}".to_vec(),
        }),
        Ok(HubResponse {
            status: 401,
            body: b"revoked".to_vec(),
        }),
    ]);

    let t0 = Instant::now();
    let wall1 = Timestamp::from_second(1_796_800_000).unwrap_or(Timestamp::UNIX_EPOCH);
    let mut shipper = TraceShipper::new(
        "https://hub.tokonomi.sh".to_owned(),
        "m_trace".to_owned(),
        "tks_trace_secret".to_owned(),
        false,
        CollectionPolicy::default(),
        t0,
    )?;

    // Upload chunk seq 0
    let (cursor1, out1) = shipper.ship_jsonl_file(
        Tool::ClaudeCode,
        &log_path,
        Some("sess-1"),
        None,
        false,
        true,
        &transport,
        t0,
        wall1,
    )?;
    assert_eq!(out1.chunks_uploaded, 1);
    assert_eq!(cursor1.next_seq, 1);
    assert_eq!(cursor1.byte_offset, std::fs::metadata(&log_path)?.len());
    assert_eq!(cursor1.source_hash.len(), 64);

    let posts1 = transport.posts();
    assert_eq!(posts1.len(), 1);
    assert_eq!(
        posts1[0].url,
        format!("https://hub.tokonomi.sh{TRACES_CHUNKS_PATH}")
    );
    assert_eq!(posts1[0].bearer.as_deref(), Some("tks_trace_secret"));
    assert_eq!(posts1[0].content_type, "application/zstd");
    let uploaded_plain = zstd::stream::decode_all(posts1[0].body.as_slice())?;
    let uploaded_text = String::from_utf8(uploaded_plain)?;
    assert!(!uploaded_text.contains("tkj_secret1234567890"));
    assert!(uploaded_text.contains(REDACTED_MARKER));
    assert_eq!(
        posts1[0].headers.get("X-Tokonomi-Tool").map(String::as_str),
        Some("claude_code")
    );
    assert_eq!(
        posts1[0]
            .headers
            .get("X-Tokonomi-Source-Hash")
            .map(String::as_str),
        Some(cursor1.source_hash.as_str())
    );
    assert_eq!(
        posts1[0].headers.get("X-Tokonomi-Seq").map(String::as_str),
        Some("0")
    );
    assert_eq!(
        posts1[0].headers.get("X-Tokonomi-Sha256").map(String::len),
        Some(64)
    );

    // Truncate file to smaller size -> source_hash MUST rotate and seq resets to 0!
    std::fs::write(&log_path, "{\"short\":1}\n")?;
    let wall2 = Timestamp::from_second(1_796_800_500).unwrap_or(Timestamp::UNIX_EPOCH);
    let (cursor2, out2) = shipper.ship_jsonl_file(
        Tool::ClaudeCode,
        &log_path,
        Some("sess-1"),
        Some(&cursor1),
        false,
        true,
        &transport,
        t0 + Duration::from_secs(5),
        wall2,
    )?;
    assert_eq!(out2.chunks_uploaded, 1);
    assert_ne!(cursor2.source_hash, cursor1.source_hash);
    assert_eq!(cursor2.next_seq, 1);
    let posts2 = transport.posts();
    assert_eq!(
        posts2[1].headers.get("X-Tokonomi-Seq").map(String::as_str),
        Some("0")
    );

    // Verify resolve_trace_cursor also rotates on file_id change
    let rotated = resolve_trace_cursor(
        Tool::ClaudeCode,
        "/tmp/a.jsonl",
        Some(&cursor2),
        Some("999:999"),
        cursor2.byte_offset + 100,
        wall2.as_microsecond() + 1_000,
    );
    assert_ne!(rotated.source_hash, cursor2.source_hash);
    assert_eq!(rotated.byte_offset, 0);
    assert_eq!(rotated.next_seq, 0);

    // Distinct source_hash when tuple fields change
    let h1 = compute_source_hash(Tool::ClaudeCode, "/a", Some("1:1"), 100);
    let h2 = compute_source_hash(Tool::Codex, "/a", Some("1:1"), 100);
    assert_ne!(h1, h2);

    // Policy disables traces -> zero HTTP requests
    let disabled_policy = CollectionPolicy {
        traces_enabled: false,
        ..CollectionPolicy::default()
    };
    shipper.apply_policy(disabled_policy, t0 + Duration::from_secs(10));
    std::fs::write(&log_path, "{\"short\":1}\n{\"more\":2}\n")?;
    let (_c_dis, out_dis) = shipper.ship_jsonl_file(
        Tool::ClaudeCode,
        &log_path,
        Some("sess-1"),
        Some(&cursor2),
        false,
        true,
        &transport,
        t0 + Duration::from_secs(10),
        wall2,
    )?;
    assert!(out_dis.disabled_by_policy);
    assert_eq!(out_dis.chunks_uploaded, 0);
    assert_eq!(transport.posts().len(), 2);

    // Re-enable traces -> 401 stops uploads and does not advance cursor
    shipper.apply_policy(CollectionPolicy::default(), t0 + Duration::from_secs(15));
    let (cursor3, out3) = shipper.ship_jsonl_file(
        Tool::ClaudeCode,
        &log_path,
        Some("sess-1"),
        Some(&cursor2),
        false,
        true,
        &transport,
        t0 + Duration::from_secs(15),
        wall2,
    )?;
    assert!(out3.revoked);
    assert!(shipper.is_revoked());
    assert_eq!(cursor3.byte_offset, cursor2.byte_offset);
    assert_eq!(cursor3.next_seq, cursor2.next_seq);
    assert_eq!(transport.posts().len(), 3);

    // Subsequent call after 401 issues no request
    let (_c4, out4) = shipper.ship_jsonl_file(
        Tool::ClaudeCode,
        &log_path,
        Some("sess-1"),
        Some(&cursor3),
        false,
        true,
        &transport,
        t0 + Duration::from_secs(20),
        wall2,
    )?;
    assert!(out4.revoked);
    assert_eq!(transport.posts().len(), 3);
    Ok(())
}
