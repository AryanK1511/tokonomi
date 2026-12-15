use std::collections::BTreeMap;
use std::path::Path;

use proptest::prelude::*;
use tokonomi_core::model::{Tool, merge_events};
use tokonomi_integrations::parsers::claude::{
    ClaudeParseContext, is_claude_subagent_path, parse_claude_bytes,
};

const GOLDEN_CLAUDE: &[u8] = include_bytes!("fixtures/claude/session_golden.jsonl");

// Covers: R-CL-1 R-CL-3 R-CL-4 R-CL-6
#[test]
fn claude_golden_dedup_cache_split_thinking_and_skips() -> Result<(), Box<dyn std::error::Error>> {
    let ctx = ClaudeParseContext {
        path_is_subagent: false,
        fallback_session_id: "fallback-sess".to_owned(),
        fallback_subagent_id: None,
    };
    let out = parse_claude_bytes(GOLDEN_CLAUDE, 0, &ctx);

    assert_eq!(out.warnings.len(), 1);
    assert_eq!(out.next_offset, u64::try_from(GOLDEN_CLAUDE.len())?);
    assert_eq!(out.events.len(), 3);

    let e1 = &out.events[0];
    assert_eq!(e1.tool, Tool::ClaudeCode);
    assert_eq!(e1.model, "claude-opus-5-5");
    assert!(!e1.is_subagent);
    assert_eq!(e1.tokens.input_tokens, 10);
    assert_eq!(e1.tokens.output_tokens, 140);
    assert_eq!(e1.tokens.thinking_tokens, 20);
    assert_eq!(e1.tokens.cache_read_tokens, 1000);
    assert_eq!(e1.tokens.cache_write_5m_tokens, 0);
    assert_eq!(e1.tokens.cache_write_1h_tokens, 500);

    let e2 = &out.events[1];
    assert_eq!(e2.model, "claude-sonnet-4-6");
    assert_eq!(e2.tokens.input_tokens, 5);
    assert_eq!(e2.tokens.output_tokens, 50);
    assert_eq!(e2.tokens.thinking_tokens, 0);
    assert_eq!(e2.tokens.cache_read_tokens, 200);
    assert_eq!(e2.tokens.cache_write_5m_tokens, 300);
    assert_eq!(e2.tokens.cache_write_1h_tokens, 0);

    let e3 = &out.events[2];
    assert!(e3.is_subagent);
    assert_eq!(e3.subagent_id.as_deref(), Some("agent-alpha"));
    assert_eq!(e3.tokens.cache_write_5m_tokens, 400);
    assert_eq!(e3.tokens.cache_write_1h_tokens, 0);
    Ok(())
}

// Covers: R-CL-2
#[test]
fn claude_subagent_path_detection_and_flagging() {
    assert!(is_claude_subagent_path(Path::new(
        "/home/dev/.claude/projects/my-proj/abc-123/subagents/agent-1.jsonl"
    )));
    assert!(!is_claude_subagent_path(Path::new(
        "/home/dev/.claude/projects/my-proj/abc-123.jsonl"
    )));

    let line = br#"{"type":"assistant","sessionId":"s1","isSidechain":false,"requestId":"r1","timestamp":"2026-12-09T16:10:00.000Z","message":{"id":"m1","role":"assistant","model":"claude-haiku-5-5","usage":{"input_tokens":5,"output_tokens":10}}}"#;
    let mut bytes = line.to_vec();
    bytes.push(b'\n');

    let ctx = ClaudeParseContext {
        path_is_subagent: true,
        fallback_session_id: "s1".to_owned(),
        fallback_subagent_id: Some("agent-1".to_owned()),
    };
    let out = parse_claude_bytes(&bytes, 0, &ctx);
    assert_eq!(out.events.len(), 1);
    assert!(out.events[0].is_subagent);
    assert_eq!(out.events[0].subagent_id.as_deref(), Some("agent-1"));
}

// Covers: R-CL-5
#[test]
fn claude_incremental_offset_skips_partial_trailing_line() -> Result<(), Box<dyn std::error::Error>>
{
    let first_line = br#"{"type":"assistant","sessionId":"s1","requestId":"r1","timestamp":"2026-12-09T16:10:00.000Z","message":{"id":"m1","role":"assistant","model":"claude-opus-5-5","usage":{"input_tokens":3,"output_tokens":7}}}
"#;
    let partial_second = br#"{"type":"assistant","sessionId":"s1","requestId":"r2""#;
    let mut buf = Vec::new();
    buf.extend_from_slice(first_line);
    buf.extend_from_slice(partial_second);

    let ctx = ClaudeParseContext::default();
    let out1 = parse_claude_bytes(&buf, 0, &ctx);
    assert_eq!(out1.events.len(), 1);
    assert!(out1.warnings.is_empty());
    assert_eq!(out1.next_offset, u64::try_from(first_line.len())?);

    buf.extend_from_slice(
        br#","timestamp":"2026-12-09T16:10:05.000Z","message":{"id":"m2","role":"assistant","model":"claude-opus-5-5","usage":{"input_tokens":4,"output_tokens":9}}}
"#,
    );
    let out2 = parse_claude_bytes(&buf, out1.next_offset, &ctx);
    assert_eq!(out2.events.len(), 1);
    assert_eq!(out2.events[0].tokens.output_tokens, 9);
    assert_eq!(out2.next_offset, u64::try_from(buf.len())?);
    Ok(())
}

// Covers: R-CL-1 R-CL-5
proptest! {
    #[test]
    fn claude_chunked_incremental_parse_matches_full_parse(
        split_point in 0usize..GOLDEN_CLAUDE.len(),
        out_a in 1u64..10_000,
        out_b in 1u64..10_000,
    ) {
        let ctx = ClaudeParseContext::default();
        let full = parse_claude_bytes(GOLDEN_CLAUDE, 0, &ctx);

        let part1 = parse_claude_bytes(&GOLDEN_CLAUDE[..split_point], 0, &ctx);
        let part2 = parse_claude_bytes(GOLDEN_CLAUDE, part1.next_offset, &ctx);

        let mut merged: BTreeMap<String, _> = BTreeMap::new();
        for ev in part1.events.into_iter().chain(part2.events) {
            merged
                .entry(ev.event_id.clone())
                .and_modify(|cur| *cur = merge_events(cur, &ev))
                .or_insert(ev);
        }
        let full_map: BTreeMap<String, _> = full
            .events
            .into_iter()
            .map(|e| (e.event_id.clone(), e))
            .collect();
        prop_assert_eq!(merged, full_map);

        let dup_jsonl = format!(
            concat!(
                r#"{{"type":"assistant","sessionId":"s","requestId":"r","timestamp":"2026-12-09T16:00:00Z","message":{{"id":"m","role":"assistant","model":"claude-opus-5-5","usage":{{"input_tokens":5,"output_tokens":{}}}}}}}"#,
                "\n",
                r#"{{"type":"assistant","sessionId":"s","requestId":"r","timestamp":"2026-12-09T16:00:01Z","message":{{"id":"m","role":"assistant","model":"claude-opus-5-5","usage":{{"input_tokens":5,"output_tokens":{}}}}}}}"#,
                "\n",
            ),
            out_a, out_b
        );
        let dup_out = parse_claude_bytes(dup_jsonl.as_bytes(), 0, &ctx);
        prop_assert_eq!(dup_out.events.len(), 1);
        prop_assert_eq!(dup_out.events[0].tokens.output_tokens, out_a.max(out_b));
    }
}
