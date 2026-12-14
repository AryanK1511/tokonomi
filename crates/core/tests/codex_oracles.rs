use std::path::Path;

use proptest::prelude::*;
use tokonomi_core::model::Tool;
use tokonomi_integrations::parsers::codex::{
    CodexCheckpoint, is_codex_archived_path, parse_codex_bytes,
};

const GOLDEN_CODEX: &[u8] = include_bytes!("fixtures/codex/rollout_golden.jsonl");

// Covers: R-CX-1 R-CX-2 R-CX-3 R-CX-6
#[test]
fn codex_golden_ignores_mirror_dedups_totals_normalizes_buckets_and_skips() {
    let out = parse_codex_bytes(GOLDEN_CODEX, 0, CodexCheckpoint::default());
    assert_eq!(out.warnings.len(), 1);
    assert_eq!(out.events.len(), 2);

    let e1 = &out.events[0];
    assert_eq!(e1.tool, Tool::Codex);
    assert_eq!(e1.session_id, "codex-sess-1");
    assert_eq!(e1.model, "gpt-5.2-codex");
    assert!(!e1.is_subagent);
    assert_eq!(e1.tokens.input_tokens, 16_915);
    assert_eq!(e1.tokens.cache_read_tokens, 15_232);
    assert_eq!(e1.tokens.cache_write_5m_tokens, 0);
    assert_eq!(e1.tokens.output_tokens, 150);
    assert_eq!(e1.tokens.thinking_tokens, 59);

    let e2 = &out.events[1];
    assert_eq!(e2.model, "codex-auto-review");
    assert_eq!(e2.tokens.input_tokens, 5_000);
    assert_eq!(e2.tokens.cache_read_tokens, 5_000);
    assert_eq!(e2.tokens.cache_write_5m_tokens, 100);
    assert_eq!(e2.tokens.output_tokens, 300);
    assert_eq!(e2.tokens.thinking_tokens, 100);

    assert!(is_codex_archived_path(Path::new(
        "/home/dev/.codex/archived_sessions/2026/rollout-1.jsonl"
    )));
    assert!(!is_codex_archived_path(Path::new(
        "/home/dev/.codex/sessions/2026/12/09/rollout-1.jsonl"
    )));
}

// Covers: R-CX-4
#[test]
fn codex_subagent_detection_via_source_and_parent_thread() {
    let subagent_jsonl = concat!(
        r#"{"timestamp":"2026-12-09T13:59:09Z","type":"session_meta","payload":{"id":"sub-1","parent_thread_id":"parent-1","source":{"subagent":{"other":"review"}}}}"#,
        "\n",
        r#"{"timestamp":"2026-12-09T13:59:10Z","type":"turn_context","payload":{"model":"codex-auto-review"}}"#,
        "\n",
        r#"{"timestamp":"2026-12-09T13:59:11Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":100,"cached_input_tokens":20,"cache_write_input_tokens":0,"output_tokens":40,"reasoning_output_tokens":10,"total_tokens":140},"last_token_usage":{"input_tokens":100,"cached_input_tokens":20,"cache_write_input_tokens":0,"output_tokens":40,"reasoning_output_tokens":10,"total_tokens":140}}}}"#,
        "\n"
    );

    let out = parse_codex_bytes(subagent_jsonl.as_bytes(), 0, CodexCheckpoint::default());
    assert_eq!(out.events.len(), 1);
    assert!(out.events[0].is_subagent);
    assert!(out.events[0].subagent_id.is_some());
}

// Covers: R-CX-2 R-CX-5
proptest! {
    #[test]
    fn codex_incremental_checkpoint_matches_full_parse(
        split_point in 0usize..GOLDEN_CODEX.len(),
        raw_input in 0u64..100_000,
        cached_ratio in 0u64..100_000,
        raw_output in 0u64..50_000,
        reasoning_ratio in 0u64..50_000,
    ) {
        let full = parse_codex_bytes(GOLDEN_CODEX, 0, CodexCheckpoint::default());

        let part1 = parse_codex_bytes(&GOLDEN_CODEX[..split_point], 0, CodexCheckpoint::default());
        let part2 = parse_codex_bytes(GOLDEN_CODEX, part1.next_offset, part1.checkpoint);

        let mut combined = part1.events;
        combined.extend(part2.events);
        prop_assert_eq!(combined, full.events);

        let cached = cached_ratio.min(raw_input.saturating_add(10));
        let reasoning = reasoning_ratio.min(raw_output.saturating_add(10));
        let doc = format!(
            concat!(
                r#"{{"timestamp":"2026-12-09T12:00:00Z","type":"session_meta","payload":{{"id":"s-p","source":"cli"}}}}"#,
                "\n",
                r#"{{"timestamp":"2026-12-09T12:00:01Z","type":"turn_context","payload":{{"model":"gpt-5"}}}}"#,
                "\n",
                r#"{{"timestamp":"2026-12-09T12:00:02Z","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{0},"cached_input_tokens":{1},"cache_write_input_tokens":0,"output_tokens":{2},"reasoning_output_tokens":{3},"total_tokens":{4}}},"last_token_usage":{{"input_tokens":{0},"cached_input_tokens":{1},"cache_write_input_tokens":0,"output_tokens":{2},"reasoning_output_tokens":{3},"total_tokens":{4}}},"last_usage_includes_reasoning":true}}}}}}"#,
                "\n"
            ),
            raw_input,
            cached,
            raw_output,
            reasoning,
            raw_input.saturating_add(raw_output)
        );
        let res = parse_codex_bytes(doc.as_bytes(), 0, CodexCheckpoint::default());
        if raw_input == 0 && cached == 0 && raw_output == 0 && reasoning == 0 {
            prop_assert!(res.events.is_empty());
        } else {
            prop_assert_eq!(res.events.len(), 1);
            let t = res.events[0].tokens;
            prop_assert_eq!(t.input_tokens, raw_input.saturating_sub(cached));
            prop_assert_eq!(t.cache_read_tokens, cached);
            prop_assert_eq!(t.output_tokens, raw_output.saturating_sub(reasoning));
            prop_assert_eq!(t.thinking_tokens, reasoning);
        }
    }
}
