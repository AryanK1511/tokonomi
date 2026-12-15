use std::collections::BTreeSet;

use jiff::Timestamp;
use proptest::prelude::*;
use tokonomi_core::model::{
    TokenCounts, Tool, UsageEvent, compute_event_id, merge_events, normalize_event,
};

fn arb_tokens() -> impl Strategy<Value = TokenCounts> {
    (
        0u64..1_000_000,
        0u64..1_000_000,
        0u64..1_000_000,
        0u64..1_000_000,
        0u64..1_000_000,
        0u64..1_000_000,
    )
        .prop_map(|(i, o, t, cr, cw5, cw1)| TokenCounts {
            input_tokens: i,
            output_tokens: o,
            thinking_tokens: t,
            cache_read_tokens: cr,
            cache_write_5m_tokens: cw5,
            cache_write_1h_tokens: cw1,
        })
}

fn arb_tool() -> impl Strategy<Value = Tool> {
    prop_oneof![
        Just(Tool::ClaudeCode),
        Just(Tool::Codex),
        Just(Tool::Antigravity),
    ]
}

// Covers: INV-1
proptest! {
    #[test]
    fn token_counts_total_is_exact_disjoint_sum(tokens in arb_tokens()) {
        let expected = tokens.input_tokens
            + tokens.output_tokens
            + tokens.thinking_tokens
            + tokens.cache_read_tokens
            + tokens.cache_write_5m_tokens
            + tokens.cache_write_1h_tokens;
        prop_assert_eq!(tokens.total(), expected);
        prop_assert_eq!(tokens.is_zero(), expected == 0);
    }
}

// Covers: INV-2 R-CORE-1
#[test]
fn event_id_is_deterministic_64_hex_and_collision_safe() {
    let id1 = compute_event_id(Tool::ClaudeCode, "sess-1", "msg-1:req-1");
    let id2 = compute_event_id(Tool::ClaudeCode, "sess-1", "msg-1:req-1");
    assert_eq!(id1, id2);
    assert_eq!(id1.len(), 64);
    assert!(
        id1.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "expected lowercase hex SHA-256, got {id1}"
    );

    let split_a = compute_event_id(Tool::ClaudeCode, "ab", "c");
    let split_b = compute_event_id(Tool::ClaudeCode, "a", "bc");
    assert_ne!(split_a, split_b);

    let claude = compute_event_id(Tool::ClaudeCode, "s1", "k1");
    let codex = compute_event_id(Tool::Codex, "s1", "k1");
    let ag = compute_event_id(Tool::Antigravity, "s1", "k1");
    assert_ne!(claude, codex);
    assert_ne!(claude, ag);
    assert_ne!(codex, ag);
}

// Covers: INV-2 R-CORE-1
proptest! {
    #[test]
    fn event_id_proptest_determinism_and_format(
        tool in arb_tool(),
        session in "[a-zA-Z0-9_-]{1,32}",
        native_key in "[a-zA-Z0-9_:-]{1,48}",
    ) {
        let a = compute_event_id(tool, &session, &native_key);
        let b = compute_event_id(tool, &session, &native_key);
        prop_assert_eq!(&a, &b);
        prop_assert_eq!(a.len(), 64);
        prop_assert!(a.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)));
    }
}

// Covers: INV-6 R-CORE-2
proptest! {
    #[test]
    fn merge_events_is_monotonic_and_retains_latest_timestamp(
        t1 in arb_tokens(),
        t2 in arb_tokens(),
        ts1 in 1_700_000_000i64..1_800_000_000,
        ts2 in 1_700_000_000i64..1_800_000_000,
    ) {
        let Some(dt1) = Timestamp::from_second(ts1).ok() else {
            return Ok(());
        };
        let Some(dt2) = Timestamp::from_second(ts2).ok() else {
            return Ok(());
        };
        let id = compute_event_id(Tool::ClaudeCode, "sess", "key");
        let e1 = UsageEvent {
            provider: None,
            billing_observed_us: None,
            billing_method: None,
            plan: None,
            actual_spend_nanodollars: None,
            response_hash: None,
            event_id: id.clone(),
            tool: Tool::ClaudeCode,
            model: String::new(),
            session_id: "sess".to_owned(),
            is_subagent: false,
            subagent_id: None,
            project: None,
            parent_session_id: None,
            timestamp: dt1,
            tokens: t1,
        };
        let e2 = UsageEvent {
            provider: None,
            billing_observed_us: None,
            billing_method: None,
            plan: None,
            actual_spend_nanodollars: None,
            response_hash: None,
            event_id: id,
            tool: Tool::ClaudeCode,
            model: "claude-sonnet-4-6".to_owned(),
            session_id: "sess".to_owned(),
            is_subagent: true,
            subagent_id: Some("agent-1".to_owned()),
            project: None,
            parent_session_id: None,
            timestamp: dt2,
            tokens: t2,
        };

        let merged = merge_events(&e1, &e2);
        prop_assert_eq!(merged.tokens.input_tokens, t1.input_tokens.max(t2.input_tokens));
        prop_assert_eq!(merged.tokens.output_tokens, t1.output_tokens.max(t2.output_tokens));
        prop_assert_eq!(merged.tokens.thinking_tokens, t1.thinking_tokens.max(t2.thinking_tokens));
        prop_assert_eq!(merged.tokens.cache_read_tokens, t1.cache_read_tokens.max(t2.cache_read_tokens));
        prop_assert_eq!(
            merged.tokens.cache_write_5m_tokens,
            t1.cache_write_5m_tokens.max(t2.cache_write_5m_tokens)
        );
        prop_assert_eq!(
            merged.tokens.cache_write_1h_tokens,
            t1.cache_write_1h_tokens.max(t2.cache_write_1h_tokens)
        );
        prop_assert!(merged.tokens.input_tokens >= e1.tokens.input_tokens);
        prop_assert!(merged.tokens.output_tokens >= e1.tokens.output_tokens);
        prop_assert_eq!(merged.timestamp, dt1.max(dt2));
        prop_assert_eq!(merged.model, "claude-sonnet-4-6");
        prop_assert!(merged.is_subagent);
        prop_assert_eq!(merged.subagent_id.as_deref(), Some("agent-1"));
    }
}

// Covers: R-CORE-3
#[test]
fn normalize_event_discards_all_zero_tokens_and_keeps_nonzero()
-> Result<(), Box<dyn std::error::Error>> {
    let ts = Timestamp::from_second(1_765_000_000)
        .ok()
        .ok_or("invalid ts")?;
    let zero_event = UsageEvent {
        provider: None,
        billing_observed_us: None,
        billing_method: None,
        plan: None,
        actual_spend_nanodollars: None,
        response_hash: None,
        event_id: compute_event_id(Tool::Codex, "s", "k"),
        tool: Tool::Codex,
        model: "gpt-5".to_owned(),
        session_id: "s".to_owned(),
        is_subagent: false,
        subagent_id: None,
        project: None,
        parent_session_id: None,
        timestamp: ts,
        tokens: TokenCounts::default(),
    };
    assert_eq!(normalize_event(zero_event.clone()), None);

    let mut nonzero = zero_event;
    nonzero.tokens.thinking_tokens = 1;
    assert_eq!(normalize_event(nonzero.clone()), Some(nonzero));
    Ok(())
}

// Covers: INV-3
#[test]
fn usage_event_schema_contains_zero_prompt_or_code_fields() -> Result<(), Box<dyn std::error::Error>>
{
    let ts = Timestamp::from_second(1_765_000_000)
        .ok()
        .ok_or("invalid ts")?;
    let event = UsageEvent {
        provider: None,
        billing_observed_us: None,
        billing_method: None,
        plan: None,
        actual_spend_nanodollars: None,
        response_hash: None,
        event_id: compute_event_id(Tool::ClaudeCode, "s1", "k1"),
        tool: Tool::ClaudeCode,
        model: "claude-opus-4-6".to_owned(),
        session_id: "s1".to_owned(),
        is_subagent: false,
        subagent_id: None,
        project: None,
        parent_session_id: None,
        timestamp: ts,
        tokens: TokenCounts {
            input_tokens: 10,
            output_tokens: 20,
            thinking_tokens: 0,
            cache_read_tokens: 0,
            cache_write_5m_tokens: 0,
            cache_write_1h_tokens: 0,
        },
    };
    let val = serde_json::to_value(&event)?;
    let obj = val.as_object().ok_or("expected JSON object")?;
    let actual_keys: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
    let allowed_keys: BTreeSet<&str> = [
        "event_id",
        "tool",
        "model",
        "session_id",
        "is_subagent",
        "subagent_id",
        "timestamp",
        "tokens",
        "project",
        "parent_session_id",
    ]
    .into_iter()
    .collect();
    assert_eq!(actual_keys, allowed_keys);
    Ok(())
}
