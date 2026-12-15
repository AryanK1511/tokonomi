use std::path::PathBuf;

use proptest::prelude::*;
use tokonomi_core::model::Tool;
use tokonomi_integrations::config::{
    CapturePolicy, CollectionPolicy, SyncPolicy, default_tokonomi_config_json,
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

    // Negative cases: unknown key, invalid tool, bad hub URL, bad plan, retention = 0.
    let bad_cases = [
        (r#"{"unknown_top": 1}"#, "unknown_top"),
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
        ..Default::default()
    };
    let remote = CollectionPolicy {
        traces: true,
        tools: vec![Tool::Codex, Tool::Antigravity],
        exclude_projects: vec!["github.com/hub/blocked".to_owned()],
        exclude_trace_projects: vec!["github.com/hub/no-trace".to_owned()],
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
            ..Default::default()
        };
        let remote = CollectionPolicy {
            traces: hub_traces,
            tools: vec![Tool::ClaudeCode, Tool::Antigravity],
            exclude_projects: vec!["hub/three".to_owned()],
            exclude_trace_projects: vec!["hub/four".to_owned()],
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
