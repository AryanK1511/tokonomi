use std::collections::BTreeSet;

use jiff::Timestamp;
use proptest::prelude::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent, compute_event_id, merge_events};
use tokonomi_core::trace::{
    TraceDoc, TraceDocKind, blob_key, compute_source_hash, decode_chunk, encode_chunk,
    export_antigravity_rows, extract_trace_docs, redact_trace_secrets, should_flush_tail,
    split_jsonl_chunks, throttle_delay_us,
};
use tokonomi_integrations::parsers::antigravity::{AntigravityRowContext, parse_gen_metadata_blob};
use tokonomi_integrations::parsers::claude::{ClaudeParseContext, parse_claude_bytes};
use tokonomi_integrations::parsers::codex::{CodexCheckpoint, parse_codex_bytes};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const MIB: usize = 1_048_576;

fn ts(secs: i64) -> Result<Timestamp, Box<dyn std::error::Error>> {
    Ok(Timestamp::from_second(secs)?)
}

fn event(
    secs: i64,
    project: Option<&str>,
    parent: Option<&str>,
) -> Result<UsageEvent, Box<dyn std::error::Error>> {
    Ok(UsageEvent {
        provider: None,
        billing_observed_us: None,
        billing_method: None,
        plan: None,
        actual_spend_nanodollars: None,
        response_hash: None,
        event_id: compute_event_id(Tool::Codex, "s1", "k1"),
        tool: Tool::Codex,
        model: "gpt-5".to_owned(),
        session_id: "s1".to_owned(),
        is_subagent: false,
        subagent_id: None,
        timestamp: ts(secs)?,
        tokens: TokenCounts {
            input_tokens: 1,
            ..TokenCounts::default()
        },
        project: project.map(str::to_owned),
        parent_session_id: parent.map(str::to_owned),
    })
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn push_varint(buf: &mut Vec<u8>, mut val: u64) {
    loop {
        let low = u8::try_from(val & 0x7F).unwrap_or(0);
        val >>= 7;
        if val == 0 {
            buf.push(low);
            break;
        }
        buf.push(low | 0x80);
    }
}

fn push_tag(buf: &mut Vec<u8>, field: u64, wire: u64) {
    push_varint(buf, (field << 3) | wire);
}

fn push_bytes_field(buf: &mut Vec<u8>, field: u64, payload: &[u8]) {
    push_tag(buf, field, 2);
    push_varint(buf, u64::try_from(payload.len()).unwrap_or(0));
    buf.extend_from_slice(payload);
}

fn gen_metadata_with_kv(kv: &[(&str, &str)]) -> Vec<u8> {
    let mut usage = Vec::new();
    push_tag(&mut usage, 2, 0);
    push_varint(&mut usage, 100);
    let mut f1 = Vec::new();
    push_bytes_field(&mut f1, 4, &usage);
    push_bytes_field(&mut f1, 19, b"gemini-4");
    for (k, v) in kv {
        let mut entry = Vec::new();
        push_bytes_field(&mut entry, 1, k.as_bytes());
        push_bytes_field(&mut entry, 2, v.as_bytes());
        push_bytes_field(&mut f1, 20, &entry);
    }
    let mut top = Vec::new();
    push_bytes_field(&mut top, 1, &f1);
    top
}

fn lines_of(bytes: &[u8]) -> Result<Vec<Value>, serde_json::Error> {
    bytes
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .map(serde_json::from_slice)
        .collect()
}

// Covers: R-STOR-2
#[test]
fn merge_prefers_non_empty_project_and_parent_then_later_timestamp() -> TestResult {
    let older_with = event(100, Some("/w/a"), Some("p-1"))?;
    let newer_without = event(200, None, None)?;
    let merged = merge_events(&newer_without, &older_with);
    assert_eq!(merged.project.as_deref(), Some("/w/a"));
    assert_eq!(merged.parent_session_id.as_deref(), Some("p-1"));
    let merged = merge_events(&older_with, &newer_without);
    assert_eq!(merged.project.as_deref(), Some("/w/a"));
    assert_eq!(merged.parent_session_id.as_deref(), Some("p-1"));

    let empty = event(300, Some(""), Some(""))?;
    let merged = merge_events(&empty, &older_with);
    assert_eq!(merged.project.as_deref(), Some("/w/a"));
    assert_eq!(merged.parent_session_id.as_deref(), Some("p-1"));

    let newer_with = event(400, Some("/w/b"), Some("p-2"))?;
    let merged = merge_events(&older_with, &newer_with);
    assert_eq!(merged.project.as_deref(), Some("/w/b"));
    assert_eq!(merged.parent_session_id.as_deref(), Some("p-2"));
    let merged = merge_events(&newer_with, &older_with);
    assert_eq!(merged.project.as_deref(), Some("/w/b"));
    assert_eq!(merged.parent_session_id.as_deref(), Some("p-2"));
    Ok(())
}

// Covers: R-STOR-2
proptest! {
    #[test]
    fn merge_never_drops_a_known_project_or_parent(
        a_secs in 0i64..1_000,
        b_secs in 0i64..1_000,
        a_project in proptest::option::of("[a-z/]{0,6}"),
        b_project in proptest::option::of("[a-z/]{0,6}"),
        a_parent in proptest::option::of("[a-z0-9]{0,6}"),
        b_parent in proptest::option::of("[a-z0-9]{0,6}"),
    ) {
        let a = event(a_secs, a_project.as_deref(), a_parent.as_deref()).map_err(|e| TestCaseError::fail(e.to_string()))?;
        let b = event(b_secs, b_project.as_deref(), b_parent.as_deref()).map_err(|e| TestCaseError::fail(e.to_string()))?;
        let merged = merge_events(&a, &b);
        let known = |v: &Option<String>| v.as_deref().is_some_and(|s| !s.is_empty());
        prop_assert_eq!(known(&merged.project), known(&a.project) || known(&b.project));
        prop_assert_eq!(known(&merged.parent_session_id), known(&a.parent_session_id) || known(&b.parent_session_id));
        if known(&merged.project) {
            prop_assert!(merged.project == a.project || merged.project == b.project);
        }
    }
}

// Covers: R-STOR-3
#[test]
fn claude_sets_project_from_record_cwd_and_never_a_parent() {
    let jsonl = concat!(
        r#"{"type":"assistant","sessionId":"s1","cwd":"/home/dev/proj","requestId":"r1","timestamp":"2026-12-09T16:10:00.000Z","message":{"id":"m1","role":"assistant","model":"claude-opus-5-5","usage":{"input_tokens":3,"output_tokens":7}}}"#,
        "\n",
        r#"{"type":"assistant","sessionId":"s1","requestId":"r2","timestamp":"2026-12-09T16:10:01.000Z","message":{"id":"m2","role":"assistant","model":"claude-opus-5-5","usage":{"input_tokens":3,"output_tokens":7}}}"#,
        "\n",
        r#"{"type":"assistant","sessionId":"s1","cwd":"","requestId":"r3","timestamp":"2026-12-09T16:10:02.000Z","message":{"id":"m3","role":"assistant","model":"claude-opus-5-5","usage":{"input_tokens":3,"output_tokens":7}}}"#,
        "\n",
    );
    let ctx = ClaudeParseContext {
        path_is_subagent: true,
        fallback_session_id: "s1".to_owned(),
        fallback_subagent_id: Some("agent-1".to_owned()),
    };
    let out = parse_claude_bytes(jsonl.as_bytes(), 0, &ctx);
    assert_eq!(out.events.len(), 3);
    assert_eq!(out.events[0].project.as_deref(), Some("/home/dev/proj"));
    assert_eq!(out.events[1].project, None);
    assert_eq!(out.events[2].project, None);
    assert!(out.events.iter().all(|e| e.parent_session_id.is_none()));
}

fn codex_doc() -> String {
    let token_count = |n: u64| {
        format!(
            r#"{{"timestamp":"2026-12-09T12:00:0{n}Z","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{t},"cached_input_tokens":0,"cache_write_input_tokens":0,"output_tokens":{t},"reasoning_output_tokens":0,"total_tokens":{tt}}},"last_token_usage":{{"input_tokens":10,"cached_input_tokens":0,"cache_write_input_tokens":0,"output_tokens":10,"reasoning_output_tokens":0,"total_tokens":20}},"last_usage_includes_reasoning":true}}}}}}"#,
            t = n * 10,
            tt = n * 20
        )
    };
    format!(
        "{}\n{}\n{}\n{}\n{}\n",
        r#"{"timestamp":"2026-12-09T12:00:00Z","type":"session_meta","payload":{"id":"child-1","cwd":"/home/dev/tokonomi","parent_thread_id":"parent-1","source":"cli"}}"#,
        r#"{"timestamp":"2026-12-09T12:00:01Z","type":"turn_context","payload":{"model":"gpt-5"}}"#,
        token_count(2),
        token_count(3),
        token_count(4),
    )
}

// Covers: R-STOR-4
#[test]
fn codex_sets_project_and_parent_from_session_meta() {
    let doc = codex_doc();
    let out = parse_codex_bytes(doc.as_bytes(), 0, CodexCheckpoint::default());
    assert_eq!(out.events.len(), 3);
    for e in &out.events {
        assert_eq!(e.project.as_deref(), Some("/home/dev/tokonomi"));
        assert_eq!(e.parent_session_id.as_deref(), Some("parent-1"));
    }

    let bare = r#"{"timestamp":"2026-12-09T12:00:00Z","type":"session_meta","payload":{"id":"solo","cwd":"","source":"cli"}}"#;
    let rest = doc.split_once('\n').map(|(_, r)| r).unwrap_or_default();
    let bare_doc = format!("{bare}\n{rest}");
    let out = parse_codex_bytes(bare_doc.as_bytes(), 0, CodexCheckpoint::default());
    assert!(!out.events.is_empty());
    assert!(
        out.events
            .iter()
            .all(|e| e.project.is_none() && e.parent_session_id.is_none())
    );
}

// Covers: R-STOR-4
proptest! {
    #[test]
    fn codex_incremental_resume_keeps_project_and_parent(split in 0usize..400) {
        let doc = codex_doc();
        let bytes = doc.as_bytes();
        let split = split.min(bytes.len());
        let full = parse_codex_bytes(bytes, 0, CodexCheckpoint::default());
        let part1 = parse_codex_bytes(&bytes[..split], 0, CodexCheckpoint::default());
        let part2 = parse_codex_bytes(bytes, part1.next_offset, part1.checkpoint);
        let mut combined = part1.events;
        combined.extend(part2.events);
        prop_assert_eq!(&combined, &full.events);
        prop_assert!(combined.iter().all(|e| e.project.as_deref() == Some("/home/dev/tokonomi")));
    }
}

// Covers: R-STOR-5
#[test]
fn antigravity_parent_from_root_cascade_then_summary_and_no_project() -> TestResult {
    let ctx = |summary_parent: Option<&str>| AntigravityRowContext {
        row_idx: 1,
        fallback_session_id: "db".to_owned(),
        summary_is_subagent: summary_parent.is_some(),
        summary_parent_id: summary_parent.map(str::to_owned),
        fallback_timestamp: Timestamp::UNIX_EPOCH,
    };

    let child = gen_metadata_with_kv(&[("cascade_id", "c-child"), ("root_cascade_id", "c-root")]);
    let ev = parse_gen_metadata_blob(&child, None, &ctx(Some("summary-parent")))
        .map_err(|w| w.message)?
        .ok_or("expected event")?;
    assert_eq!(ev.parent_session_id.as_deref(), Some("c-root"));
    assert_eq!(ev.project, None);

    let same_root = gen_metadata_with_kv(&[("cascade_id", "c-1"), ("root_cascade_id", "c-1")]);
    let ev = parse_gen_metadata_blob(&same_root, None, &ctx(Some("summary-parent")))
        .map_err(|w| w.message)?
        .ok_or("expected event")?;
    assert_eq!(ev.parent_session_id.as_deref(), Some("summary-parent"));

    let ev = parse_gen_metadata_blob(&same_root, None, &ctx(None))
        .map_err(|w| w.message)?
        .ok_or("expected event")?;
    assert_eq!(ev.parent_session_id, None);
    assert_eq!(ev.project, None);
    Ok(())
}

// Covers: R-STOR-10
#[test]
fn source_hash_matches_length_prefixed_sha256_golden() {
    assert_eq!(
        compute_source_hash(
            Tool::ClaudeCode,
            "/home/dev/.claude/projects/p/s1.jsonl",
            Some("dev:42:ino:7"),
            1_765_000_000_000_000,
        ),
        "68e0d42b1dcdd8718791564fbd6ae970d53cfdf852a357da6a59c832f31aba92"
    );
    assert_eq!(
        compute_source_hash(
            Tool::Antigravity,
            "/home/dev/.gemini/antigravity-cli/conversations/c1.db",
            None,
            1_765_000_000_000_000,
        ),
        "3878555ae8be7bf168aac4563a035951840055be9effd16396d5c142cf716b28"
    );
}

// Covers: R-STOR-10
proptest! {
    #[test]
    fn source_hash_is_deterministic_and_sensitive_to_every_field(
        path in "[a-z/]{1,12}",
        file_id in "[a-z0-9:]{1,8}",
        generation in 0i64..i64::MAX,
    ) {
        let base = compute_source_hash(Tool::Codex, &path, Some(&file_id), generation);
        prop_assert_eq!(base.len(), 64);
        prop_assert!(base.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
        prop_assert_eq!(&base, &compute_source_hash(Tool::Codex, &path, Some(&file_id), generation));
        prop_assert_ne!(&base, &compute_source_hash(Tool::ClaudeCode, &path, Some(&file_id), generation));
        prop_assert_ne!(&base, &compute_source_hash(Tool::Codex, &format!("{path}x"), Some(&file_id), generation));
        prop_assert_ne!(&base, &compute_source_hash(Tool::Codex, &path, Some(&format!("{file_id}x")), generation));
        prop_assert_ne!(&base, &compute_source_hash(Tool::Codex, &path, Some(&file_id), generation ^ 1));
    }
}

fn line_bytes(len: usize, fill: u8) -> Vec<u8> {
    let mut v = vec![fill; len];
    v.push(b'\n');
    v
}

// Covers: R-STOR-11
proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    #[test]
    fn chunker_cuts_greedy_whole_line_chunks_up_to_one_mib(
        lens in proptest::collection::vec(0usize..400_000, 1..12),
        partial in 0usize..2_000,
    ) {
        let mut pending = Vec::new();
        for (i, len) in lens.iter().enumerate() {
            pending.extend(line_bytes(*len, b'a' + u8::try_from(i % 26).unwrap_or(0)));
        }
        let complete_len = pending.len();
        pending.extend(vec![b'z'; partial]);

        let split = split_jsonl_chunks(&pending, false);
        let consumed = usize::try_from(split.consumed).unwrap_or(usize::MAX);
        prop_assert!(consumed <= complete_len);
        let joined: Vec<u8> = split.chunks.concat();
        prop_assert_eq!(&joined[..], &pending[..consumed]);

        let line_lens: Vec<usize> = lens.iter().map(|l| l + 1).collect();
        let mut line_idx = 0usize;
        for chunk in &split.chunks {
            prop_assert_eq!(chunk.last(), Some(&b'\n'));
            let mut used = 0usize;
            let mut count = 0usize;
            while used < chunk.len() {
                used += line_lens[line_idx];
                line_idx += 1;
                count += 1;
            }
            prop_assert_eq!(used, chunk.len());
            prop_assert!(count == 1 || chunk.len() <= MIB);
            if count >= 1 && chunk.len() <= MIB && line_idx < line_lens.len() {
                prop_assert!(chunk.len() + line_lens[line_idx] > MIB);
            }
        }
        let remaining: usize = line_lens[line_idx..].iter().sum();
        prop_assert!(remaining < MIB);
    }
}

// Covers: R-STOR-12
#[test]
fn chunker_isolates_long_lines_and_replaces_lines_over_sixteen_mib() -> TestResult {
    let small = line_bytes(10, b's');
    let long = line_bytes(2 * MIB, b'l');
    let mut pending = small.clone();
    pending.extend(&long);
    pending.extend(&small);
    let split = split_jsonl_chunks(&pending, false);
    assert_eq!(split.chunks, vec![small.clone(), long.clone()]);
    assert_eq!(split.consumed, u64::try_from(small.len() + long.len())?);

    let at_cap = line_bytes(16 * MIB, b'c');
    let split = split_jsonl_chunks(&at_cap, false);
    assert_eq!(split.chunks, vec![at_cap.clone()]);

    let over_cap = line_bytes(17 * MIB, b'o');
    let split = split_jsonl_chunks(&over_cap, false);
    assert_eq!(split.chunks.len(), 1);
    let marker: Value = serde_json::from_slice(
        split.chunks[0]
            .strip_suffix(b"\n")
            .ok_or("marker must end with newline")?,
    )?;
    assert_eq!(marker, json!({ "tokonomi_truncated_line_bytes": 17 * MIB }));
    assert_eq!(split.consumed, u64::try_from(over_cap.len())?);
    Ok(())
}

// Covers: R-STOR-13
#[test]
fn tail_flush_emits_short_complete_lines_only_when_requested_and_idle() {
    let pending = b"{\"a\":1}\n{\"b\":2}\n{\"partial\"";
    let held = split_jsonl_chunks(pending, false);
    assert!(held.chunks.is_empty());
    assert_eq!(held.consumed, 0);

    let flushed = split_jsonl_chunks(pending, true);
    assert_eq!(flushed.chunks, vec![b"{\"a\":1}\n{\"b\":2}\n".to_vec()]);
    assert_eq!(flushed.consumed, 16);

    assert!(!should_flush_tail(1_000, 1_000 + 299_999_999));
    assert!(should_flush_tail(1_000, 1_000 + 300_000_000));
    assert!(should_flush_tail(1_000, 1_000 + 900_000_000));
}

// Covers: R-STOR-14
#[test]
fn antigravity_export_emits_schema_less_trees_after_saved_indices() -> TestResult {
    let mut flat = Vec::new();
    push_tag(&mut flat, 1, 0);
    push_varint(&mut flat, 150);
    push_bytes_field(&mut flat, 2, b"hello world");

    let mut nested_inner = Vec::new();
    push_tag(&mut nested_inner, 1, 0);
    push_varint(&mut nested_inner, 7);
    let mut mixed = Vec::new();
    push_bytes_field(&mut mixed, 3, &nested_inner);
    push_tag(&mut mixed, 4, 5);
    mixed.extend_from_slice(&1u32.to_le_bytes());
    push_tag(&mut mixed, 6, 1);
    mixed.extend_from_slice(&2u64.to_le_bytes());
    push_bytes_field(&mut mixed, 7, &[0xff, 0xfe]);

    let mut meta = Vec::new();
    push_tag(&mut meta, 1, 0);
    push_varint(&mut meta, 42);

    let steps = vec![(1, flat.clone()), (2, flat), (3, mixed)];
    let gen_metadata = vec![(5, meta)];
    let export = export_antigravity_rows(&steps, &gen_metadata, Some(1), None);

    assert!(export.warnings.is_empty());
    assert_eq!(export.bytes.last(), Some(&b'\n'));
    assert_eq!(
        lines_of(&export.bytes)?,
        vec![
            json!({"table":"steps","idx":2,"fields":{"1":[150],"2":["hello world"]}}),
            json!({"table":"steps","idx":3,"fields":{"3":[{"1":[7]}],"4":[1],"6":[2],"7":[{"b64":"//4="}]}}),
            json!({"table":"gen_metadata","idx":5,"fields":{"1":[42]}}),
        ]
    );
    assert_eq!(export.last_row_idx, Some(3));
    assert_eq!(export.last_meta_idx, Some(5));

    let none_new = export_antigravity_rows(&steps, &gen_metadata, Some(3), Some(5));
    assert!(none_new.bytes.is_empty());
    assert_eq!(none_new.last_row_idx, Some(3));
    assert_eq!(none_new.last_meta_idx, Some(5));
    Ok(())
}

// Covers: R-STOR-15
#[test]
fn antigravity_export_falls_back_to_base64_and_continues() -> TestResult {
    let mut ok = Vec::new();
    push_tag(&mut ok, 1, 0);
    push_varint(&mut ok, 9);
    let steps = vec![(4, vec![0x08]), (5, ok)];
    let export = export_antigravity_rows(&steps, &[], None, None);
    assert_eq!(export.warnings.len(), 1);
    assert_eq!(
        lines_of(&export.bytes)?,
        vec![
            json!({"table":"steps","idx":4,"b64":"CA=="}),
            json!({"table":"steps","idx":5,"fields":{"1":[9]}}),
        ]
    );
    assert_eq!(export.last_row_idx, Some(5));
    Ok(())
}

const SECRETS_IN: &str = concat!(
    r#"{"text":"key tkj_AbCdEf0123456789-_xyz and sk-ant-api03-AbCdEf0123456789_xyz-ABC ok"}"#,
    "\n",
    r#"{"text":"openai sk-proj-AbCdEf0123456789abcdEF and sk-AbCdEf0123456789abcdEFgh"}"#,
    "\n",
    r#"{"text":"google AIzaSyA1234567890abcdefghijklmnopqrstu"}"#,
    "\n",
    r#"{"text":"gh ghp_abcdefghijklmnopqrstuvwxyz0123456789 pat github_pat_11ABCDEFG0123456789_abcdefghijklmnop"}"#,
    "\n",
    r#"{"text":"slack xoxb-1234-5678-abcdEFGH stripe sk_live_abcdEFGH1234 rk_live_abcdEFGH1234"}"#,
    "\n",
    r#"{"text":"aws AKIAIOSFODNN7EXAMPLE ASIAABCDEFGHIJKLMNOP"}"#,
    "\n",
    r#"{"cmd":"curl -H 'Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.payload.sig' https://x"}"#,
    "\n",
    r#"{"out":"-----BEGIN RSA PRIVATE KEY-----\nMIIBOgIBAAJBAK\n-----END RSA PRIVATE KEY-----"}"#,
    "\n",
    r#"{"cmd":"export OPENAI_API_KEY=abc123def DB_PASSWORD='hunter2' GH_TOKEN=t0k3n client_secret=s3cr3t"}"#,
    "\n",
    r#"{"text":"task-runner-abcdefghijklmnopqrstuvwxyz sha 0123456789abcdef plain text"}"#,
    "\n",
);

const SECRETS_OUT: &str = concat!(
    r#"{"text":"key [REDACTED] and [REDACTED] ok"}"#,
    "\n",
    r#"{"text":"openai [REDACTED] and [REDACTED]"}"#,
    "\n",
    r#"{"text":"google [REDACTED]"}"#,
    "\n",
    r#"{"text":"gh [REDACTED] pat [REDACTED]"}"#,
    "\n",
    r#"{"text":"slack [REDACTED] stripe [REDACTED] [REDACTED]"}"#,
    "\n",
    r#"{"text":"aws [REDACTED] [REDACTED]"}"#,
    "\n",
    r#"{"cmd":"curl -H 'Authorization: Bearer [REDACTED]' https://x"}"#,
    "\n",
    r#"{"out":"[REDACTED]"}"#,
    "\n",
    r#"{"cmd":"export OPENAI_API_KEY=[REDACTED] DB_PASSWORD='[REDACTED]' GH_TOKEN=[REDACTED] client_secret=[REDACTED]"}"#,
    "\n",
    r#"{"text":"task-runner-abcdefghijklmnopqrstuvwxyz sha 0123456789abcdef plain text"}"#,
    "\n",
);

// Covers: R-STOR-16
#[test]
fn trace_redactor_replaces_every_listed_secret_form_and_nothing_else() -> TestResult {
    let out = redact_trace_secrets(SECRETS_IN.as_bytes());
    assert_eq!(String::from_utf8(out)?, SECRETS_OUT);

    let clean = "fn main() { println!(\"monkeys and tokens are words\"); }\n";
    assert_eq!(redact_trace_secrets(clean.as_bytes()), clean.as_bytes());
    Ok(())
}

fn trace_input() -> impl Strategy<Value = Vec<u8>> {
    let piece = prop_oneof![
        proptest::collection::vec(any::<u8>(), 0..32),
        Just(b"\n".to_vec()),
        Just(b"tks_AbCd0123".to_vec()),
        Just(b"sk-ant-api03-AbCdEf0123456789".to_vec()),
        Just(b"AKIAIOSFODNN7EXAMPLE".to_vec()),
        Just(b"Bearer abc.def.ghi".to_vec()),
        Just(b"API_KEY=v4lue".to_vec()),
        Just(b"-----BEGIN PRIVATE KEY-----\nabc\n-----END PRIVATE KEY-----".to_vec()),
        Just(b"[REDACTED]".to_vec()),
    ];
    proptest::collection::vec(piece, 0..24).prop_map(|v| v.concat())
}

// Covers: R-STOR-17
proptest! {
    #[test]
    fn trace_redactor_is_idempotent_and_keeps_newline_count(input in trace_input()) {
        let once = redact_trace_secrets(&input);
        let twice = redact_trace_secrets(&once);
        prop_assert_eq!(&once, &twice);
        let newlines = |b: &[u8]| b.iter().filter(|c| **c == b'\n').count();
        prop_assert_eq!(newlines(&once), newlines(&input));
    }
}

// Covers: R-STOR-18
#[test]
fn chunk_encoder_redacts_before_zstd_and_hashes_compressed_bytes() -> TestResult {
    let encoded = encode_chunk(SECRETS_IN.as_bytes())?;
    assert_eq!(
        encoded.compressed.get(..4),
        Some(&[0x28, 0xb5, 0x2f, 0xfd][..])
    );
    assert_eq!(encoded.sha256, sha256_hex(&encoded.compressed));
    let plain = zstd::decode_all(&encoded.compressed[..])?;
    assert_eq!(String::from_utf8(plain)?, SECRETS_OUT);
    assert_eq!(decode_chunk(&encoded.compressed)?, SECRETS_OUT.as_bytes());
    Ok(())
}

// Covers: R-STOR-18
proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn chunk_encode_decode_round_trips_to_redacted_bytes(input in trace_input()) {
        let encoded = encode_chunk(&input).map_err(|e| TestCaseError::fail(e.to_string()))?;
        prop_assert_eq!(&encoded.sha256, &sha256_hex(&encoded.compressed));
        let decoded = decode_chunk(&encoded.compressed).map_err(|e| TestCaseError::fail(e.to_string()))?;
        prop_assert_eq!(decoded, redact_trace_secrets(&input));
    }
}

// Covers: R-STOR-19
#[test]
fn blob_keys_use_s3_style_layout_with_zero_padded_seq() {
    let hash = "68e0d42b1dcdd8718791564fbd6ae970d53cfdf852a357da6a59c832f31aba92";
    assert_eq!(
        blob_key("m_abc", Tool::ClaudeCode, hash, 7),
        format!("traces/m_abc/claude_code/{hash}/00000007.zst")
    );
    assert_eq!(
        blob_key("m_abc", Tool::Antigravity, hash, 123_456_789),
        format!("traces/m_abc/antigravity/{hash}/123456789.zst")
    );
}

// Covers: R-STOR-20
proptest! {
    #[test]
    fn backfill_throttle_holds_one_mib_per_second_and_live_is_unthrottled(
        sent in 0u64..200_000_000,
        elapsed in 0u64..120_000_000,
    ) {
        prop_assert_eq!(throttle_delay_us(sent, elapsed, false), 0);
        let delay = throttle_delay_us(sent, elapsed, true);
        let rate = 1_048_576u128;
        let budget = |us: u64| u128::from(us) * rate;
        let needed = u128::from(sent) * 1_000_000;
        prop_assert!(budget(elapsed + delay) >= needed);
        if delay > 0 {
            prop_assert!(budget(elapsed + delay - 1) < needed);
        }
    }
}

fn kinds_and_text(docs: &[TraceDoc]) -> Vec<(TraceDocKind, String)> {
    docs.iter().map(|d| (d.kind, d.text.clone())).collect()
}

// Covers: R-STOR-32
#[test]
fn claude_trace_extraction_maps_prompts_replies_tool_calls_and_outputs() -> TestResult {
    let jsonl = concat!(
        r#"{"type":"user","timestamp":"2026-12-09T16:10:00.000Z","message":{"role":"user","content":"fix the flaky test"}}"#,
        "\n",
        r#"{"type":"assistant","timestamp":"2026-12-09T16:10:01.000Z","message":{"role":"assistant","content":[{"type":"thinking","thinking":"hmm"},{"type":"text","text":"I will run the suite"},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"cargo nextest run"}}]}}"#,
        "\n",
        r#"{"type":"user","timestamp":"2026-12-09T16:10:02.000Z","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"test result: 3 failed"}]}}"#,
        "\n",
        "not json\n",
        r#"{"type":"user","timestamp":"2026-12-09T16:10:03.000Z","message":{"role":"user","content":[{"type":"text","text":"also check lints"}]}}"#,
        "\n",
    );
    let docs = extract_trace_docs(Tool::ClaudeCode, jsonl.as_bytes());
    assert_eq!(docs.len(), 5);
    let kinds: Vec<TraceDocKind> = docs.iter().map(|d| d.kind).collect();
    assert_eq!(
        kinds,
        vec![
            TraceDocKind::Prompt,
            TraceDocKind::Reply,
            TraceDocKind::ToolCall,
            TraceDocKind::ToolOutput,
            TraceDocKind::Prompt,
        ]
    );
    assert_eq!(docs[0].text, "fix the flaky test");
    assert_eq!(
        docs[0].timestamp_us,
        Some(
            "2026-12-09T16:10:00Z"
                .parse::<Timestamp>()?
                .as_microsecond()
        )
    );
    assert_eq!(docs[1].text, "I will run the suite");
    assert!(docs[2].text.contains("Bash") && docs[2].text.contains("cargo nextest run"));
    assert_eq!(docs[3].text, "test result: 3 failed");
    assert_eq!(docs[4].text, "also check lints");
    Ok(())
}

// Covers: R-STOR-32
#[test]
fn codex_trace_extraction_maps_response_items() -> TestResult {
    let jsonl = concat!(
        r#"{"timestamp":"2026-12-09T12:00:00Z","type":"session_meta","payload":{"id":"cx1","cwd":"/w"}}"#,
        "\n",
        r#"{"timestamp":"2026-12-09T12:00:01Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"rename the module"}]}}"#,
        "\n",
        r#"{"timestamp":"2026-12-09T12:00:02Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Renaming now"}]}}"#,
        "\n",
        r#"{"timestamp":"2026-12-09T12:00:03Z","type":"response_item","payload":{"type":"function_call","name":"shell","arguments":"{\"command\":[\"git\",\"mv\",\"a.rs\",\"b.rs\"]}","call_id":"c1"}}"#,
        "\n",
        r#"{"timestamp":"2026-12-09T12:00:04Z","type":"response_item","payload":{"type":"function_call_output","call_id":"c1","output":"renamed a.rs"}}"#,
        "\n",
        r#"{"timestamp":"2026-12-09T12:00:05Z","type":"response_item","payload":{"type":"message","role":"developer","content":[{"type":"input_text","text":"system rules"}]}}"#,
        "\n",
    );
    let docs = extract_trace_docs(Tool::Codex, jsonl.as_bytes());
    let got = kinds_and_text(&docs);
    assert_eq!(got.len(), 4);
    assert_eq!(
        got[0],
        (TraceDocKind::Prompt, "rename the module".to_owned())
    );
    assert_eq!(got[1], (TraceDocKind::Reply, "Renaming now".to_owned()));
    assert_eq!(got[2].0, TraceDocKind::ToolCall);
    assert!(got[2].1.contains("shell") && got[2].1.contains("git"));
    assert_eq!(
        got[3],
        (TraceDocKind::ToolOutput, "renamed a.rs".to_owned())
    );
    assert_eq!(
        docs[3].timestamp_us,
        Some(
            "2026-12-09T12:00:04Z"
                .parse::<Timestamp>()?
                .as_microsecond()
        )
    );
    Ok(())
}

// Covers: R-STOR-32
#[test]
fn antigravity_trace_extraction_indexes_step_string_leaves_as_replies() {
    let jsonl = concat!(
        r#"{"table":"steps","idx":1,"fields":{"1":[5],"2":["run the build"],"3":[{"1":["nested reply"]}]}}"#,
        "\n",
        r#"{"table":"gen_metadata","idx":2,"fields":{"19":["gemini-4"]}}"#,
        "\n",
        "{broken\n",
    );
    let docs = extract_trace_docs(Tool::Antigravity, jsonl.as_bytes());
    let got: BTreeSet<(TraceDocKind, String)> = kinds_and_text(&docs).into_iter().collect();
    let want: BTreeSet<(TraceDocKind, String)> = [
        (TraceDocKind::Reply, "run the build".to_owned()),
        (TraceDocKind::Reply, "nested reply".to_owned()),
    ]
    .into_iter()
    .collect();
    assert_eq!(got, want);
    assert!(docs.iter().all(|d| d.timestamp_us.is_none()));
}
