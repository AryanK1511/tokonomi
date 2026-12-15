use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Barrier;
use tokonomi_core::model::Tool;

use proptest::prelude::*;
use tempfile::TempDir;
use tokonomi_agent::config::{SourcesConfig, resolve_sources};
use tokonomi_agent::init::{
    CreateOutcome, build_initial_config, create_config_no_clobber, initial_config_json,
};
use tokonomi_agent::live_config::{ConfigReloadOutcome, LiveConfigLoader};
use tokonomi_integrations::config::{SourcesSection, parse_tokonomi_config};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const ORCA: &str = "Library/Application Support/orca/agy-sessions";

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
        SourcesConfig::from([
            (Tool::ClaudeCode, vec![h.join(".claude/projects")]),
            (
                Tool::Codex,
                vec![
                    h.join(".codex/sessions"),
                    h.join(".codex/archived_sessions")
                ]
            ),
            (
                Tool::Antigravity,
                vec![h.join(".gemini/antigravity-cli/conversations")]
            )
        ])
    );

    for name in ["s-b", "s-a"] {
        fs::create_dir_all(h.join(ORCA).join(name).join("conversations"))?;
    }
    let partial: SourcesSection =
        serde_json::from_str(r#"{"claude_code":{"enabled":true},"codex":{}}"#)?;
    let resolved = resolve_sources(&partial, h);
    assert_eq!(
        resolved.dirs(Tool::ClaudeCode),
        vec![h.join(".claude/projects")]
    );
    assert_eq!(
        resolved.dirs(Tool::Codex),
        vec![
            h.join(".codex/sessions"),
            h.join(".codex/archived_sessions")
        ]
    );
    assert_eq!(
        resolved.dirs(Tool::Antigravity),
        vec![
            h.join(".gemini/antigravity-cli/conversations"),
            h.join(ORCA).join("s-a/conversations"),
            h.join(ORCA).join("s-b/conversations"),
        ]
    );
    Ok(())
}

// Covers: R-INIT-3
#[test]
fn explicit_codex_folders_do_not_expand_into_sibling_archives() -> TestResult {
    let home = TempDir::new()?;
    let active = home.path().join(".codex/sessions");
    fs::create_dir_all(home.path().join(".codex/archived_sessions"))?;
    let configured: SourcesSection = serde_json::from_value(serde_json::json!({
        "codex": {"sessions_dirs": [active]}
    }))?;
    assert_eq!(
        resolve_sources(&configured, home.path()).dirs(Tool::Codex),
        [active]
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

    let configured: SourcesSection = serde_json::from_value(serde_json::json!({
        "claude_code":{"projects_dirs":[r.join("x/*/logs"),r.join("lit*eral")]},
        "codex":{"sessions_dirs":[]}, "antigravity":{"conversations_dirs":[]}
    }))?;
    let first = resolve_sources(&configured, r);
    assert_eq!(
        first.dirs(Tool::ClaudeCode),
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
        second.dirs(Tool::ClaudeCode),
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
        let configured:SourcesSection = serde_json::from_value(serde_json::json!({
            "claude_code":{"enabled":false,"projects_dirs":[]},
            "codex":{"sessions_dirs":[root.path().join("p/*/c")]},
            "antigravity":{"enabled":false}
        })).map_err(|e| TestCaseError::fail(e.to_string()))?;
        let expected: Vec<PathBuf> =
            names.iter().map(|n| root.path().join("p").join(n).join("c")).collect();
        let resolved=resolve_sources(&configured, root.path()); prop_assert_eq!(resolved.dirs(Tool::Codex), expected);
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
        SourcesConfig::from([
            (Tool::ClaudeCode, Vec::new()),
            (Tool::Codex, Vec::new()),
            (Tool::Antigravity, vec![h.join("ag")])
        ])
    );
    Ok(())
}

fn expected_initial_config(h: &Path) -> serde_json::Value {
    serde_json::json!({
        "db_path": h.join(".local/share/tokonomi/tokonomi.sqlite"),
        "sources": {},
        "reporting_time_zone": null,
        "watcher": { "debounce_ms": 300, "rescan_interval_secs": 300, "wake_jump_threshold_secs": 30 },
        "capture": {
            "traces": true,
            "exclude_projects": [],
            "exclude_trace_projects": [],
            "trace_retention_days": null
        },
        "sync": { "usage": true, "traces": true },
        "hub": {
            "local_collection": true,
            "server": { "url": "http://127.0.0.1:7742" },
            "logging": {
                "traces": true,
                "exclude_projects": [],
                "exclude_trace_projects": []
            },
            "machines": {}
        }
    })
}

// Covers: R-INIT-9
#[test]
fn initial_config_writes_absolute_defaults_independent_of_accounts() -> TestResult {
    let home = TempDir::new()?;
    let h = home.path();
    write_claude_account(h, r#"{"oauthAccount":{"organizationType":"claude_pro"}}"#)?;
    write_codex_log(
        h,
        "2026/12/10/rollout-a.jsonl",
        &[codex_line("2026-12-10T10:00:00Z", "plus")],
    )?;

    let raw = expected_initial_config(h);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&initial_config_json(h))?,
        raw
    );
    let expected = parse_tokonomi_config(&raw.to_string())?;
    assert_eq!(build_initial_config(h), expected);
    assert_eq!(parse_tokonomi_config(&initial_config_json(h))?, expected);

    let empty_home = TempDir::new()?;
    let bare = build_initial_config(empty_home.path());
    assert_eq!(
        bare,
        parse_tokonomi_config(&expected_initial_config(empty_home.path()).to_string())?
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

// Covers: R-INIT-21
#[test]
fn initializer_ignores_auth_json_and_writes_no_other_account_values() -> TestResult {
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

    let json = initial_config_json(h);
    for secret in ["leak-me", "Leaky Name", "Leak Org", "sk-"] {
        assert!(!json.contains(secret), "initial config leaked `{secret}`");
    }

    let source = include_str!("../src/init.rs");
    for forbidden in [
        ".claude.json",
        "initial_subscriptions",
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
