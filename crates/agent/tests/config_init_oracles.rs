use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Barrier;
use std::time::{Duration, SystemTime};

use proptest::prelude::*;
use tempfile::TempDir;
use tokonomi_agent::config::{SourcesConfig, resolve_sources};
use tokonomi_agent::init::{
    CreateOutcome, build_initial_config, create_config_no_clobber, initial_config_json,
};
use tokonomi_agent::live_config::{ConfigReloadOutcome, LiveConfigLoader};
use tokonomi_core::config::{
    AntigravitySource, ClaudeCodeSource, CodexSource, SourcesSection, Subscription, TokonomiConfig,
    parse_tokonomi_config,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const ORCA: &str = "Library/Application Support/orca/agy-sessions";

fn sub(provider: &str, plan: &str) -> Subscription {
    Subscription {
        provider: provider.to_owned(),
        plan: plan.to_owned(),
        custom_monthly_nanodollars: None,
    }
}

fn subs_for(config: &TokonomiConfig, provider: &str) -> Vec<Subscription> {
    config
        .subscriptions
        .iter()
        .filter(|s| s.provider == provider)
        .cloned()
        .collect()
}

fn write_claude_account(home: &Path, body: &str) -> TestResult {
    fs::write(home.join(".claude.json"), body)?;
    Ok(())
}

fn codex_line(timestamp: &str, plan: &str) -> String {
    format!(
        r#"{{"timestamp":"{timestamp}","type":"event_msg","payload":{{"type":"token_count","info":null,"rate_limits":{{"limit_id":"codex","plan_type":"{plan}"}}}}}}"#
    )
}

fn write_codex_log(
    home: &Path,
    rel: &str,
    lines: &[String],
) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let path = home.join(".codex/sessions").join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&path, lines.join("\n") + "\n")?;
    Ok(path)
}

fn set_mtime(path: &Path, time: SystemTime) -> TestResult {
    fs::File::options()
        .write(true)
        .open(path)?
        .set_modified(time)?;
    Ok(())
}

fn dir_entries(dir: &Path) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir)? {
        names.push(entry?.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    Ok(names)
}

// Covers: R-INIT-3
#[test]
fn omitted_sources_resolve_to_default_folders_including_orca_sessions() -> TestResult {
    let home = TempDir::new()?;
    let h = home.path();
    let bare = resolve_sources(&SourcesSection::default(), h);
    assert_eq!(
        bare,
        SourcesConfig {
            claude_projects_dirs: vec![h.join(".claude/projects")],
            codex_sessions_dirs: vec![h.join(".codex/sessions")],
            antigravity_dirs: vec![h.join(".gemini/antigravity-cli/conversations")],
        }
    );

    for name in ["s-b", "s-a"] {
        fs::create_dir_all(h.join(ORCA).join(name).join("conversations"))?;
    }
    let partial: SourcesSection =
        serde_json::from_str(r#"{"claude_code":{"enabled":true},"codex":{}}"#)?;
    let resolved = resolve_sources(&partial, h);
    assert_eq!(
        resolved.claude_projects_dirs,
        vec![h.join(".claude/projects")]
    );
    assert_eq!(
        resolved.codex_sessions_dirs,
        vec![h.join(".codex/sessions")]
    );
    assert_eq!(
        resolved.antigravity_dirs,
        vec![
            h.join(".gemini/antigravity-cli/conversations"),
            h.join(ORCA).join("s-a/conversations"),
            h.join(ORCA).join("s-b/conversations"),
        ]
    );
    Ok(())
}

// Covers: R-INIT-4
#[test]
fn empty_folder_lists_resolve_to_no_folders() -> TestResult {
    let home = TempDir::new()?;
    let configured: SourcesSection = serde_json::from_str(
        r#"{"claude_code":{"projects_dirs":[]},"codex":{"sessions_dirs":[]},"antigravity":{"conversations_dirs":[]}}"#,
    )?;
    assert_eq!(
        resolve_sources(&configured, home.path()),
        SourcesConfig::default()
    );
    Ok(())
}

// Covers: R-INIT-5
#[test]
fn single_segment_star_expands_sorted_and_is_re_expanded_each_call() -> TestResult {
    let root = TempDir::new()?;
    let r = root.path();
    for name in ["zeta", "alpha", "m*"] {
        fs::create_dir_all(r.join("x").join(name))?;
    }
    fs::write(r.join("x").join("not-a-dir"), "file")?;
    fs::create_dir_all(r.join("lit*eral"))?;
    fs::create_dir_all(r.join("litXeral"))?;

    let configured = SourcesSection {
        claude_code: ClaudeCodeSource {
            enabled: true,
            projects_dirs: Some(vec![r.join("x/*/logs"), r.join("lit*eral")]),
        },
        codex: CodexSource {
            enabled: true,
            sessions_dirs: Some(Vec::new()),
        },
        antigravity: AntigravitySource {
            enabled: true,
            conversations_dirs: Some(Vec::new()),
        },
    };
    let first = resolve_sources(&configured, r);
    assert_eq!(
        first.claude_projects_dirs,
        vec![
            r.join("x/alpha/logs"),
            r.join("x/m*/logs"),
            r.join("x/zeta/logs"),
            r.join("lit*eral"),
        ]
    );

    fs::create_dir_all(r.join("x/beta"))?;
    let second = resolve_sources(&configured, r);
    assert_eq!(
        second.claude_projects_dirs,
        vec![
            r.join("x/alpha/logs"),
            r.join("x/beta/logs"),
            r.join("x/m*/logs"),
            r.join("x/zeta/logs"),
            r.join("lit*eral"),
        ]
    );
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]
    // Covers: R-INIT-5
    #[test]
    fn star_expansion_equals_sorted_existing_directory_names(
        names in proptest::collection::btree_set("[a-z0-9_-]{1,8}", 0..6)
    ) {
        let root = TempDir::new().map_err(|e| TestCaseError::fail(e.to_string()))?;
        for name in &names {
            fs::create_dir_all(root.path().join("p").join(name))
                .map_err(|e| TestCaseError::fail(e.to_string()))?;
        }
        let configured = SourcesSection {
            claude_code: ClaudeCodeSource { enabled: false, projects_dirs: Some(Vec::new()) },
            codex: CodexSource { enabled: true, sessions_dirs: Some(vec![root.path().join("p/*/c")]) },
            antigravity: AntigravitySource { enabled: false, conversations_dirs: None },
        };
        let expected: Vec<PathBuf> =
            names.iter().map(|n| root.path().join("p").join(n).join("c")).collect();
        prop_assert_eq!(resolve_sources(&configured, root.path()).codex_sessions_dirs, expected);
    }
}

// Covers: R-INIT-6
#[test]
fn disabled_tools_resolve_to_no_folders_even_with_dirs_listed() -> TestResult {
    let home = TempDir::new()?;
    let h = home.path();
    let configured: SourcesSection = serde_json::from_str(&format!(
        r#"{{"claude_code":{{"enabled":false,"projects_dirs":["{c}"]}},"codex":{{"enabled":false}},"antigravity":{{"conversations_dirs":["{a}"]}}}}"#,
        c = h.join("claude").display(),
        a = h.join("ag").display()
    ))?;
    assert_eq!(
        resolve_sources(&configured, h),
        SourcesConfig {
            claude_projects_dirs: Vec::new(),
            codex_sessions_dirs: Vec::new(),
            antigravity_dirs: vec![h.join("ag")],
        }
    );
    Ok(())
}

fn expected_initial_config(h: &Path, subscriptions: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "db_path": h.join(".local/share/tokonomi/tokonomi.sqlite"),
        "sources": {
            "claude_code": { "enabled": true, "projects_dirs": [h.join(".claude/projects")] },
            "codex": { "enabled": true, "sessions_dirs": [h.join(".codex/sessions")] },
            "antigravity": { "enabled": true, "conversations_dirs": [
                h.join(".gemini/antigravity-cli/conversations"),
                h.join(ORCA).join("*/conversations")
            ] }
        },
        "watcher": { "debounce_ms": 300, "rescan_interval_secs": 300, "wake_jump_threshold_secs": 30 },
        "subscriptions": subscriptions,
        "capture": {
            "traces": true,
            "exclude_projects": [],
            "exclude_trace_projects": [],
            "redaction": { "enabled": true, "extra_patterns": [] },
            "trace_retention_days": null
        },
        "sync": { "usage": true, "traces": true },
        "hub": {
            "server": { "url": "http://127.0.0.1:7742" },
            "logging": {
                "traces": true,
                "tools": ["claude_code", "codex", "antigravity"],
                "exclude_projects": [],
                "exclude_trace_projects": [],
                "redaction": { "enabled": true, "extra_patterns": [] }
            },
            "machines": {}
        }
    })
}

// Covers: R-INIT-9, R-INIT-20
#[test]
fn initial_config_writes_absolute_defaults_and_inferred_subscriptions() -> TestResult {
    let home = TempDir::new()?;
    let h = home.path();
    write_claude_account(h, r#"{"oauthAccount":{"organizationType":"claude_pro"}}"#)?;
    write_codex_log(
        h,
        "2026/12/10/rollout-a.jsonl",
        &[codex_line("2026-12-10T10:00:00Z", "plus")],
    )?;

    let expected = parse_tokonomi_config(
        &expected_initial_config(
            h,
            serde_json::json!([
                { "provider": "anthropic", "plan": "pro" },
                { "provider": "openai", "plan": "plus" }
            ]),
        )
        .to_string(),
    )?;
    assert_eq!(build_initial_config(h), expected);
    assert_eq!(parse_tokonomi_config(&initial_config_json(h))?, expected);
    assert!(subs_for(&expected, "google").is_empty());

    let empty_home = TempDir::new()?;
    let bare = build_initial_config(empty_home.path());
    assert_eq!(
        bare,
        parse_tokonomi_config(
            &expected_initial_config(empty_home.path(), serde_json::json!([])).to_string()
        )?
    );
    assert!(!empty_home.path().join(".claude/projects").exists());
    Ok(())
}

// Covers: R-INIT-10
#[test]
fn no_clobber_create_writes_once_and_never_replaces_existing_file() -> TestResult {
    let dir = TempDir::new()?;
    let nested = dir.path().join("a/b/config.json");
    assert_eq!(
        create_config_no_clobber(&nested, "{\"first\":1}")?,
        CreateOutcome::Created
    );
    assert_eq!(fs::read_to_string(&nested)?, "{\"first\":1}");
    assert_eq!(
        dir_entries(&dir.path().join("a/b"))?,
        vec!["config.json".to_owned()]
    );

    assert_eq!(
        create_config_no_clobber(&nested, "{\"second\":2}")?,
        CreateOutcome::AlreadyExists
    );
    assert_eq!(fs::read_to_string(&nested)?, "{\"first\":1}");
    assert_eq!(
        dir_entries(&dir.path().join("a/b"))?,
        vec!["config.json".to_owned()]
    );
    Ok(())
}

// Covers: R-INIT-10
#[test]
fn concurrent_creators_produce_exactly_one_winner_and_no_temp_files() -> TestResult {
    let dir = TempDir::new()?;
    let target = dir.path().join("config.json");
    let barrier = Barrier::new(8);
    let results: Vec<(String, std::io::Result<CreateOutcome>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let target = &target;
                let barrier = &barrier;
                scope.spawn(move || {
                    let body = format!("{{\"writer\":{i}}}");
                    barrier.wait();
                    let outcome = create_config_no_clobber(target, &body);
                    (body, outcome)
                })
            })
            .collect();
        handles.into_iter().filter_map(|h| h.join().ok()).collect()
    });
    assert_eq!(results.len(), 8);
    let mut winners = Vec::new();
    for (body, outcome) in results {
        match outcome? {
            CreateOutcome::Created => winners.push(body),
            CreateOutcome::AlreadyExists => {}
        }
    }
    assert_eq!(
        winners.len(),
        1,
        "exactly one creator must win: {winners:?}"
    );
    assert_eq!(fs::read_to_string(&target)?, winners[0]);
    assert_eq!(dir_entries(dir.path())?, vec!["config.json".to_owned()]);
    Ok(())
}

// Covers: R-INIT-14
#[test]
fn deleted_config_mid_run_keeps_last_valid_config_and_is_not_recreated() -> TestResult {
    let dir = TempDir::new()?;
    let path = dir.path().join("config.json");
    fs::write(&path, r#"{"watcher":{"debounce_ms":777}}"#)?;
    let mut loader = LiveConfigLoader::load(path.clone())?;
    assert_eq!(loader.active().watcher.debounce_ms, 777);

    fs::remove_file(&path)?;
    assert_eq!(loader.reload_if_changed(), ConfigReloadOutcome::Unchanged);
    assert_eq!(loader.active().watcher.debounce_ms, 777);
    assert!(!path.exists());
    Ok(())
}

// Covers: R-INIT-16, R-INIT-17
#[test]
fn claude_plan_inferred_from_organization_type_with_tier_refining_max() -> TestResult {
    let cases: [(Option<&str>, Option<&str>); 13] = [
        (
            Some(r#"{"oauthAccount":{"organizationType":"claude_pro"}}"#),
            Some("pro"),
        ),
        (
            Some(
                r#"{"oauthAccount":{"organizationType":" Claude_Max ","organizationRateLimitTier":"default_claude_max_5x"}}"#,
            ),
            Some("max"),
        ),
        (
            Some(
                r#"{"oauthAccount":{"organizationType":"claude_max","organizationRateLimitTier":" DEFAULT_CLAUDE_MAX_20X "}}"#,
            ),
            Some("ultra"),
        ),
        (
            Some(
                r#"{"oauthAccount":{"organizationType":"claude_max","organizationRateLimitTier":"max_20x"}}"#,
            ),
            Some("ultra"),
        ),
        (
            Some(
                r#"{"oauthAccount":{"organizationType":"claude_pro","organizationRateLimitTier":"default_claude_max_20x"}}"#,
            ),
            Some("pro"),
        ),
        (
            Some(
                r#"{"oauthAccount":{"organizationType":"claude_max","organizationRateLimitTier":"default_claude_ai"}}"#,
            ),
            None,
        ),
        (
            Some(r#"{"oauthAccount":{"organizationType":"claude_max"}}"#),
            None,
        ),
        (
            Some(
                r#"{"oauthAccount":{"organizationType":"unknown","organizationRateLimitTier":"default_claude_max_20x"}}"#,
            ),
            None,
        ),
        (
            Some(r#"{"oauthAccount":{"organizationType":"claude_team"}}"#),
            None,
        ),
        (Some(r#"{"oauthAccount":{"organizationType":""}}"#), None),
        (Some(r#"{"numStartups":3}"#), None),
        (Some("{ not json"), None),
        (None, None),
    ];
    for (body, expected) in cases {
        let home = TempDir::new()?;
        if let Some(body) = body {
            write_claude_account(home.path(), body)?;
        }
        let config = build_initial_config(home.path());
        let want: Vec<Subscription> = expected.map(|p| sub("anthropic", p)).into_iter().collect();
        assert_eq!(subs_for(&config, "anthropic"), want, "case {body:?}");
        assert!(subs_for(&config, "openai").is_empty(), "case {body:?}");
        assert!(subs_for(&config, "google").is_empty(), "case {body:?}");
    }
    Ok(())
}

// Covers: R-INIT-18
#[test]
fn codex_plan_comes_from_latest_token_count_timestamp_not_file_mtime_or_path() -> TestResult {
    let home = TempDir::new()?;
    let h = home.path();
    let resumed = write_codex_log(
        h,
        "2026/11/28/rollout-resumed.jsonl",
        &[codex_line("2026-11-28T16:09:45Z", "prolite")],
    )?;
    let current = write_codex_log(
        h,
        "2026/12/10/rollout-current.jsonl",
        &[
            codex_line("2026-12-11T09:00:00.500Z", "plus"),
            codex_line("2026-12-10T08:00:00Z", "prolite"),
        ],
    )?;
    write_codex_log(
        h,
        "2026/12/12/notes.txt",
        &[codex_line("2026-12-12T23:59:59Z", "go")],
    )?;
    set_mtime(
        &current,
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000),
    )?;
    set_mtime(&resumed, SystemTime::now())?;

    let config = build_initial_config(h);
    assert_eq!(subs_for(&config, "openai"), vec![sub("openai", "plus")]);
    assert!(subs_for(&config, "anthropic").is_empty());
    Ok(())
}

// Covers: R-INIT-18, R-INIT-19, R-INIT-20
#[test]
fn codex_plan_type_mapping_skips_ambiguous_and_unknown_values() -> TestResult {
    let cases = [
        ("free", Some("free")),
        ("go", Some("go")),
        ("plus", Some("plus")),
        (" PLUS ", Some("plus")),
        ("business", Some("business")),
        ("team", Some("business")),
        ("prolite", Some("pro_100")),
        ("pro", None),
        ("unknown", None),
        ("", None),
        ("enterprise", None),
        ("edu", None),
    ];
    for (plan_type, expected) in cases {
        let home = TempDir::new()?;
        write_codex_log(
            home.path(),
            "2026/12/10/rollout.jsonl",
            &[codex_line("2026-12-10T10:00:00Z", plan_type)],
        )?;
        let config = build_initial_config(home.path());
        let want: Vec<Subscription> = expected.map(|p| sub("openai", p)).into_iter().collect();
        assert_eq!(subs_for(&config, "openai"), want, "plan_type {plan_type:?}");
        assert!(subs_for(&config, "google").is_empty());
    }
    Ok(())
}

// Covers: R-INIT-19
#[test]
fn codex_inference_skips_garbage_and_logs_without_plan_type() -> TestResult {
    let home = TempDir::new()?;
    let h = home.path();
    write_codex_log(
        h,
        "2026/12/10/rollout-noise.jsonl",
        &[
            "{ not json".to_owned(),
            r#"{"timestamp":"2026-12-10T10:00:00Z","type":"session_meta","payload":{"id":"cx"}}"#.to_owned(),
            r#"{"timestamp":"2026-12-10T10:00:01Z","type":"event_msg","payload":{"type":"token_count","info":null}}"#.to_owned(),
        ],
    )?;
    let bad_utf8 = h.join(".codex/sessions/2026/12/10/rollout-binary.jsonl");
    fs::write(&bad_utf8, [0xff, 0xfe, 0x00, b'\n'])?;
    assert!(subs_for(&build_initial_config(h), "openai").is_empty());

    write_codex_log(
        h,
        "2026/12/09/rollout-ok.jsonl",
        &[codex_line("2026-12-09T10:00:00Z", "go")],
    )?;
    assert_eq!(
        subs_for(&build_initial_config(h), "openai"),
        vec![sub("openai", "go")]
    );
    Ok(())
}

// Covers: R-INIT-21
#[test]
fn inference_ignores_auth_json_and_writes_no_other_account_values() -> TestResult {
    let home = TempDir::new()?;
    let h = home.path();
    write_claude_account(
        h,
        r#"{"oauthAccount":{"organizationType":"claude_pro","emailAddress":"leak-me@example.com","accountUuid":"uuid-leak-me","displayName":"Leaky Name","organizationName":"Leak Org"},"userID":"user-leak-me"}"#,
    )?;
    fs::create_dir_all(h.join(".codex"))?;
    fs::write(
        h.join(".codex/auth.json"),
        r#"{"auth_mode":"chatgpt","OPENAI_API_KEY":"sk-leak-me","tokens":{"id_token":"x.eyJodHRwczovL2FwaS5vcGVuYWkuY29tL2F1dGgiOnsiY2hhdGdwdF9wbGFuX3R5cGUiOiJwbHVzIn19.y"}}"#,
    )?;

    let config = build_initial_config(h);
    assert!(
        subs_for(&config, "openai").is_empty(),
        "auth.json must never be read for plan inference"
    );
    let json = initial_config_json(h);
    for secret in ["leak-me", "Leaky Name", "Leak Org", "sk-"] {
        assert!(!json.contains(secret), "initial config leaked `{secret}`");
    }

    let source = include_str!("../src/init.rs");
    for forbidden in [
        "auth.json",
        "find-generic-password",
        "Keychain",
        "keychain",
        "curl",
        "TcpStream",
    ] {
        assert!(
            !source.contains(forbidden),
            "config initializer must not reference `{forbidden}`"
        );
    }
    Ok(())
}
