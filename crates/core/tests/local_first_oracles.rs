use std::path::PathBuf;

use proptest::prelude::*;
use tokonomi_core::model::Tool;
use tokonomi_core::redact::redact_trace_bytes;
use tokonomi_integrations::config::{
    CapturePolicy, CollectionPolicy, RedactionPolicy, SyncPolicy, default_tokonomi_config_json,
    parse_tokonomi_config, resolve_effective_sync_filter,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

// Covers: R-LFT-6
#[test]
fn tokonomi_config_defaults_full_parse_and_validation_errors() -> TestResult {
    let default_parsed = parse_tokonomi_config(&default_tokonomi_config_json())?;
    let empty_parsed = parse_tokonomi_config("{}")?;
    assert_eq!(default_parsed, empty_parsed);
    assert!(empty_parsed.capture.traces);
    assert_eq!(
        empty_parsed.capture.tools,
        tokonomi_integrations::registry::Registry::builtin().tools()
    );
    assert!(empty_parsed.capture.exclude_projects.is_empty());
    assert!(empty_parsed.capture.exclude_trace_projects.is_empty());
    assert!(empty_parsed.capture.redaction.enabled);
    assert_eq!(empty_parsed.capture.trace_retention_days, None);
    assert!(empty_parsed.sync.usage);
    assert!(empty_parsed.sync.traces);
    assert_eq!(empty_parsed.hub.server_url, "http://127.0.0.1:7742");
    assert!(
        empty_parsed.hub.local_collection,
        "hub.local_collection must default to true when omitted"
    );
    assert!(
        default_parsed.hub.local_collection,
        "default_tokonomi_config_json must set hub.local_collection = true"
    );

    let custom = parse_tokonomi_config(
        r#"{
          "db_path": "/tmp/custom.sqlite",
          "sources": {
            "claude_code": { "projects_dirs": ["/tmp/claude"] },
            "codex": { "enabled": false },
            "antigravity": { "enabled": false }
          },
          "watcher": { "debounce_ms": 500 },
          "subscriptions": [{ "id": "anthropic", "provider": "anthropic", "plan": "max" }],
          "capture": {
            "traces": false,
            "exclude_projects": ["github.com/org/secret"],
            "exclude_trace_projects": ["github.com/org/private/*"],
            "redaction": { "enabled": true, "extra_patterns": ["CORP_[0-9]+"] },
            "trace_retention_days": 90
          },
          "sync": { "usage": true, "traces": false },
          "hub": {
            "server": { "url": "https://hub.example.com" },
            "local_collection": false,
            "logging": { "traces": false, "tools": ["claude_code", "codex"] },
            "machines": {}
          }
        }"#,
    )?;
    assert_eq!(custom.db_path, Some(PathBuf::from("/tmp/custom.sqlite")));
    assert_eq!(custom.watcher.debounce_ms, 500);
    assert!(!custom.capture.traces);
    assert_eq!(
        custom.capture.tools,
        empty_parsed
            .capture
            .tools
            .iter()
            .copied()
            .filter(|tool| ![Tool::Codex, Tool::Antigravity].contains(tool))
            .collect::<Vec<_>>()
    );
    assert_eq!(custom.capture.trace_retention_days, Some(90));
    assert!(custom.sync.usage);
    assert!(!custom.sync.traces);
    assert_eq!(custom.hub.server_url, "https://hub.example.com");
    assert!(!custom.hub.local_collection);

    // Negative cases: unknown key, invalid regex, invalid tool, bad hub URL, bad plan, retention = 0.
    let bad_cases = [
        (r#"{"unknown_top": 1}"#, "unknown_top"),
        (
            r#"{"capture":{"redaction":{"extra_patterns":["[unclosed"]}}}"#,
            "[unclosed",
        ),
        (r#"{"sources":{"cursor":{}}}"#, "cursor"),
        (
            r#"{"hub":{"server":{"url":"http://remote.example.com:7742"}}}"#,
            "url",
        ),
        (
            r#"{"subscriptions":[{"id":"unknown","provider":"unknown","plan":"tier"}]}"#,
            "unknown",
        ),
        (
            r#"{"capture":{"trace_retention_days":0}}"#,
            "trace_retention_days",
        ),
        (r#"{"hub":{"local_collection":"yes"}}"#, "local_collection"),
    ];
    for (raw, expected_hint) in bad_cases {
        let err = parse_tokonomi_config(raw)
            .err()
            .ok_or_else(|| format!("expected rejection for {raw}"))?;
        assert!(
            err.message
                .to_ascii_lowercase()
                .contains(&expected_hint.to_ascii_lowercase()),
            "error `{}` should mention `{expected_hint}` for input `{raw}`",
            err.message
        );
    }
    Ok(())
}

// Covers: R-LFT-9
#[test]
fn effective_sync_filter_intersects_capture_sync_and_remote_policy() {
    let capture = CapturePolicy {
        traces: true,
        tools: vec![Tool::ClaudeCode, Tool::Codex],
        exclude_projects: vec!["github.com/local/blocked".to_owned()],
        exclude_trace_projects: vec!["github.com/local/no-trace/*".to_owned()],
        redaction: RedactionPolicy::default(),
        trace_retention_days: None,
    };
    let remote = CollectionPolicy {
        traces: true,
        tools: vec![Tool::Codex, Tool::Antigravity],
        exclude_projects: vec!["github.com/hub/blocked".to_owned()],
        exclude_trace_projects: vec!["github.com/hub/no-trace".to_owned()],
        redaction: RedactionPolicy::default(),
    };

    let both_on = resolve_effective_sync_filter(
        &capture,
        &SyncPolicy {
            usage: true,
            traces: true,
        },
        &remote,
    );
    assert!(both_on.allows_usage(Tool::Codex, Some("github.com/acme/app")));
    assert!(both_on.allows_trace(Tool::Codex, Some("github.com/acme/app")));
    // Tool intersection keeps only Codex.
    assert!(!both_on.allows_usage(Tool::ClaudeCode, Some("github.com/acme/app")));
    assert!(!both_on.allows_usage(Tool::Antigravity, Some("github.com/acme/app")));
    assert!(!both_on.allows_trace(Tool::ClaudeCode, Some("github.com/acme/app")));
    // Local and remote exclude_projects block both usage and traces.
    assert!(!both_on.allows_usage(Tool::Codex, Some("github.com/local/blocked")));
    assert!(!both_on.allows_trace(Tool::Codex, Some("github.com/local/blocked")));
    assert!(!both_on.allows_usage(Tool::Codex, Some("github.com/hub/blocked/sub")));
    assert!(!both_on.allows_trace(Tool::Codex, Some("github.com/hub/blocked/sub")));
    // Local and remote exclude_trace_projects allow usage but block traces.
    assert!(both_on.allows_usage(Tool::Codex, Some("github.com/local/no-trace/repo")));
    assert!(!both_on.allows_trace(Tool::Codex, Some("github.com/local/no-trace/repo")));
    assert!(both_on.allows_usage(Tool::Codex, Some("github.com/hub/no-trace")));
    assert!(!both_on.allows_trace(Tool::Codex, Some("github.com/hub/no-trace")));

    // Disabling sync.traces blocks trace upload while keeping usage sync enabled.
    let traces_off = resolve_effective_sync_filter(
        &capture,
        &SyncPolicy {
            usage: true,
            traces: false,
        },
        &remote,
    );
    assert!(traces_off.allows_usage(Tool::Codex, Some("github.com/acme/app")));
    assert!(!traces_off.allows_trace(Tool::Codex, Some("github.com/acme/app")));

    // Disabling remote collection_policy.traces also blocks trace upload.
    let mut remote_no_traces = remote.clone();
    remote_no_traces.traces = false;
    let hub_off =
        resolve_effective_sync_filter(&capture, &SyncPolicy::default(), &remote_no_traces);
    assert!(hub_off.allows_usage(Tool::Codex, Some("github.com/acme/app")));
    assert!(!hub_off.allows_trace(Tool::Codex, Some("github.com/acme/app")));

    // Disabling sync.usage blocks usage upload.
    let usage_off = resolve_effective_sync_filter(
        &capture,
        &SyncPolicy {
            usage: false,
            traces: true,
        },
        &remote,
    );
    assert!(!usage_off.allows_usage(Tool::Codex, Some("github.com/acme/app")));
}

proptest! {
    // Covers: R-LFT-9
    #[test]
    fn effective_sync_filter_never_weakens_local_or_remote_exclusions(
        sync_usage in any::<bool>(),
        sync_traces in any::<bool>(),
        hub_traces in any::<bool>(),
        project in "[a-z]{1,6}/[a-z]{1,6}",
    ) {
        let capture = CapturePolicy {
            traces: true,
            tools: vec![Tool::ClaudeCode, Tool::Codex],
            exclude_projects: vec!["secret/one".to_owned()],
            exclude_trace_projects: vec!["private/two".to_owned()],
            redaction: RedactionPolicy::default(),
            trace_retention_days: None,
        };
        let remote = CollectionPolicy {
            traces: hub_traces,
            tools: vec![Tool::ClaudeCode, Tool::Antigravity],
            exclude_projects: vec!["hub/three".to_owned()],
            exclude_trace_projects: vec!["hub/four".to_owned()],
            redaction: RedactionPolicy::default(),
        };
        let filter = resolve_effective_sync_filter(
            &capture,
            &SyncPolicy { usage: sync_usage, traces: sync_traces },
            &remote,
        );
        if !sync_usage {
            prop_assert!(!filter.allows_usage(Tool::ClaudeCode, Some(&project)));
        }
        if !sync_traces || !hub_traces {
            prop_assert!(!filter.allows_trace(Tool::ClaudeCode, Some(&project)));
        }
        prop_assert!(!filter.allows_usage(Tool::Codex, Some(&project)));
        prop_assert!(!filter.allows_usage(Tool::Antigravity, Some(&project)));
        prop_assert!(!filter.allows_usage(Tool::ClaudeCode, Some("secret/one")));
        prop_assert!(!filter.allows_trace(Tool::ClaudeCode, Some("secret/one")));
        prop_assert!(!filter.allows_usage(Tool::ClaudeCode, Some("hub/three")));
        prop_assert!(!filter.allows_trace(Tool::ClaudeCode, Some("private/two")));
        prop_assert!(!filter.allows_trace(Tool::ClaudeCode, Some("hub/four")));
    }
}

// Covers: R-LFT-10
#[test]
fn unified_redactor_redacts_tokonomi_tokens_unconditionally_and_all_patterns_when_enabled() {
    let input = concat!(
        "join=tkj_abcDEF0123456789_- secret=tks_XYZ9876543210_-\n",
        "anthropic=sk-ant-api03-1234567890abcdef openai=sk-proj-1234567890abcdef1234\n",
        "gh=ghp_1234567890abcdefghij1234 aws=AKIAIOSFODNN7EXAMPLE\n",
        "Authorization: Bearer super_secret_bearer_token\n",
        "postgres://alice:s3cr3tpass@db.internal:5432/app\n",
        "MY_API_KEY=value12345 custom=CORP_998877\n",
        "-----BEGIN PRIVATE KEY-----\nline1\nline2\n-----END PRIVATE KEY-----\n",
        "clean text stays intact\n"
    )
    .as_bytes();

    // Even with redaction.enabled = false, Tokonomi tkj_/tks_ tokens must be redacted.
    let disabled = RedactionPolicy {
        enabled: false,
        extra_patterns: vec!["CORP_[0-9]+".to_owned()],
    };
    let out_disabled = redact_trace_bytes(input, &disabled);
    let out_disabled_str = String::from_utf8_lossy(&out_disabled);
    assert!(!out_disabled_str.contains("tkj_abcDEF0123456789_-"));
    assert!(!out_disabled_str.contains("tks_XYZ9876543210_-"));
    assert!(out_disabled_str.contains("CORP_998877"));
    assert_eq!(
        out_disabled.iter().filter(|b| **b == b'\n').count(),
        input.iter().filter(|b| **b == b'\n').count()
    );

    // With redaction.enabled = true, every built-in secret and extra_pattern is redacted.
    let enabled = RedactionPolicy {
        enabled: true,
        extra_patterns: vec!["CORP_[0-9]+".to_owned()],
    };
    let out = redact_trace_bytes(input, &enabled);
    let out_str = String::from_utf8_lossy(&out);
    for leaked in [
        "tkj_abcDEF0123456789_-",
        "tks_XYZ9876543210_-",
        "sk-ant-api03-1234567890abcdef",
        "sk-proj-1234567890abcdef1234",
        "ghp_1234567890abcdefghij1234",
        "AKIAIOSFODNN7EXAMPLE",
        "super_secret_bearer_token",
        "s3cr3tpass",
        "value12345",
        "CORP_998877",
        "BEGIN PRIVATE KEY",
        "line1",
    ] {
        assert!(
            !out_str.contains(leaked),
            "leaked `{leaked}` in:\n{out_str}"
        );
    }
    assert!(out_str.contains("clean text stays intact"));
    assert_eq!(
        out.iter().filter(|b| **b == b'\n').count(),
        input.iter().filter(|b| **b == b'\n').count()
    );
    assert_eq!(redact_trace_bytes(&out, &enabled), out);
}

proptest! {
    // Covers: R-LFT-10
    #[test]
    fn unified_redactor_is_idempotent_and_preserves_newlines(
        input in "[A-Za-z0-9_:=./ \n-]{0,200}",
        enabled in any::<bool>(),
    ) {
        let policy = RedactionPolicy {
            enabled,
            extra_patterns: vec!["CUSTOM_[0-9]{4}".to_owned()],
        };
        let once = redact_trace_bytes(input.as_bytes(), &policy);
        let twice = redact_trace_bytes(&once, &policy);
        prop_assert_eq!(&once, &twice);
        prop_assert_eq!(
            once.iter().filter(|b| **b == b'\n').count(),
            input.as_bytes().iter().filter(|b| **b == b'\n').count()
        );
    }
}
