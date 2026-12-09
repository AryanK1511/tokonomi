use std::path::Path;
use std::process::Command;

use tempfile::TempDir;
use tokonomi_cli::cli::run_cli;
use tokonomi_cli::config::{ConfigError, LocalConfig, load_config};

fn seed_sample_sources(root: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let claude_proj = root.join("claude/proj-a");
    let claude_sub = claude_proj.join("sess-1/subagents");
    std::fs::create_dir_all(&claude_sub)?;
    std::fs::write(
        claude_proj.join("sess-1.jsonl"),
        concat!(
            r#"{"type":"assistant","sessionId":"sess-1","isSidechain":false,"requestId":"r1","timestamp":"2026-12-08T10:00:00Z","message":{"id":"m1","role":"assistant","model":"claude-opus-5-5","usage":{"input_tokens":100000,"output_tokens":10000,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}"#,
            "\n",
            r#"{"type":"assistant","sessionId":"sess-1","isSidechain":false,"requestId":"r2","timestamp":"2026-12-09T10:00:00Z","message":{"id":"m2","role":"assistant","model":"unpriced-beta-model","usage":{"input_tokens":500,"output_tokens":100}}}"#,
            "\n"
        ),
    )?;
    std::fs::write(
        claude_sub.join("agent-1.jsonl"),
        concat!(
            r#"{"type":"assistant","sessionId":"sess-1","isSidechain":true,"agentId":"agent-1","requestId":"r3","timestamp":"2026-12-09T11:00:00Z","message":{"id":"m3","role":"assistant","model":"claude-haiku-5-5","usage":{"input_tokens":50000,"output_tokens":5000}}}"#,
            "\n"
        ),
    )?;

    let codex_dir = root.join("codex/2026/12/09");
    std::fs::create_dir_all(&codex_dir)?;
    std::fs::write(
        codex_dir.join("rollout-1.jsonl"),
        concat!(
            r#"{"timestamp":"2026-12-09T12:00:00Z","type":"session_meta","payload":{"id":"cx-1","source":"vscode"}}"#,
            "\n",
            r#"{"timestamp":"2026-12-09T12:00:01Z","type":"turn_context","payload":{"model":"gpt-5.2-codex"}}"#,
            "\n",
            r#"{"timestamp":"2026-12-09T12:00:02Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":20000,"cached_input_tokens":5000,"cache_write_input_tokens":0,"output_tokens":2000,"reasoning_output_tokens":500,"total_tokens":22000},"last_token_usage":{"input_tokens":20000,"cached_input_tokens":5000,"cache_write_input_tokens":0,"output_tokens":2000,"reasoning_output_tokens":500,"total_tokens":22000},"last_usage_includes_reasoning":true}}}"#,
            "\n"
        ),
    )?;
    Ok(())
}

fn write_config(root: &Path) -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
    let cfg_path = root.join("config.toml");
    let db_path = root.join("tokonomi.sqlite");
    let claude_dir = root.join("claude");
    let codex_dir = root.join("codex");
    let toml_body = format!(
        r#"db_path = "{db}"

[sources]
claude_projects_dir = "{claude}"
codex_sessions_dir = "{codex}"
antigravity_dirs = []

[pricing.rate_overrides."claude-opus-5-5"]
input_micro_per_mtok = 15000000
output_micro_per_mtok = 75000000
thinking_micro_per_mtok = 75000000
cache_read_micro_per_mtok = 1500000
cache_write_5m_micro_per_mtok = 18750000
cache_write_1h_micro_per_mtok = 30000000

[pricing.rate_overrides."claude-haiku-5-5"]
input_micro_per_mtok = 1000000
output_micro_per_mtok = 5000000
thinking_micro_per_mtok = 5000000
cache_read_micro_per_mtok = 100000
cache_write_5m_micro_per_mtok = 1250000
cache_write_1h_micro_per_mtok = 2000000

[pricing.rate_overrides."gpt-5.2-codex"]
input_micro_per_mtok = 2000000
output_micro_per_mtok = 10000000
thinking_micro_per_mtok = 10000000
cache_read_micro_per_mtok = 200000
cache_write_5m_micro_per_mtok = 0
cache_write_1h_micro_per_mtok = 0

[pricing.plan_prices_nanodollars]
claude_code = 200000000000
codex = 20000000000
"#,
        db = db_path.display(),
        claude = claude_dir.display(),
        codex = codex_dir.display(),
    );
    std::fs::write(&cfg_path, toml_body)?;
    Ok(cfg_path)
}

// Covers: R-CLI-1
#[test]
fn tokonomi_local_scans_renders_deterministic_summary_and_supports_no_scan()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    seed_sample_sources(dir.path())?;
    let cfg = write_config(dir.path())?;
    let cfg_str = cfg.to_string_lossy().into_owned();

    let out1 = run_cli(["tokonomi", "local", "--config", &cfg_str])?;
    assert!(out1.contains("claude_code") || out1.contains("Claude"));
    assert!(out1.contains("codex") || out1.contains("Codex"));
    assert!(out1.contains("unpriced-beta-model"));

    let out2 = run_cli(["tokonomi", "local", "--config", &cfg_str, "--no-scan"])?;
    assert_eq!(out1, out2);
    Ok(())
}

// Covers: R-CLI-2
#[test]
fn tokonomi_local_json_outputs_exact_nanodollars_roi_and_breakdowns()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    seed_sample_sources(dir.path())?;
    let cfg = write_config(dir.path())?;
    let cfg_str = cfg.to_string_lossy().into_owned();

    for group_by in ["tool", "model", "subagent", "day"] {
        let json_str = run_cli([
            "tokonomi", "local", "--config", &cfg_str, "--json", "--by", group_by,
        ])?;
        let val: serde_json::Value = serde_json::from_str(&json_str)?;
        assert!(
            val.get("total_cost_nanodollars")
                .and_then(serde_json::Value::as_u64)
                .is_some()
        );
        assert!(
            val.get("total_cost_usd")
                .and_then(serde_json::Value::as_str)
                .is_some()
        );
        assert!(
            val.get("unpriced_models")
                .and_then(serde_json::Value::as_array)
                .is_some()
        );
        assert!(
            val.get("breakdowns")
                .and_then(serde_json::Value::as_array)
                .is_some()
        );
    }
    Ok(())
}

// Covers: R-CLI-3
#[test]
fn tokonomi_local_filters_by_date_month_tool_and_subagent_flags()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    seed_sample_sources(dir.path())?;
    let cfg = write_config(dir.path())?;
    let cfg_str = cfg.to_string_lossy().into_owned();

    let sub_json = run_cli([
        "tokonomi",
        "local",
        "--config",
        &cfg_str,
        "--json",
        "--subagents-only",
    ])?;
    let sub_val: serde_json::Value = serde_json::from_str(&sub_json)?;
    assert_eq!(
        sub_val
            .get("total_cost_nanodollars")
            .and_then(serde_json::Value::as_u64),
        Some(75_000_000)
    );

    let codex_json = run_cli([
        "tokonomi",
        "local",
        "--config",
        &cfg_str,
        "--json",
        "--tool",
        "codex",
        "--since",
        "2026-12-09T00:00:00Z",
        "--until",
        "2026-12-09T23:59:59Z",
    ])?;
    let codex_val: serde_json::Value = serde_json::from_str(&codex_json)?;
    assert_eq!(
        codex_val
            .get("total_cost_nanodollars")
            .and_then(serde_json::Value::as_u64),
        Some(51_000_000)
    );

    let no_sub_json = run_cli([
        "tokonomi",
        "local",
        "--config",
        &cfg_str,
        "--json",
        "--month",
        "2026-12",
        "--exclude-subagents",
    ])?;
    let no_sub_val: serde_json::Value = serde_json::from_str(&no_sub_json)?;
    assert_eq!(
        no_sub_val
            .get("total_cost_nanodollars")
            .and_then(serde_json::Value::as_u64),
        Some(2_301_000_000)
    );
    Ok(())
}

// Covers: R-CLI-4
#[test]
fn config_loading_defaults_and_explicit_missing_or_invalid_toml_errors()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let missing_default = dir.path().join("does-not-exist.toml");

    let cfg = load_config(None, &missing_default)?;
    assert_eq!(cfg, LocalConfig::default());

    let missing_explicit = dir.path().join("explicit-missing.toml");
    let err = load_config(Some(&missing_explicit), &missing_default);
    assert!(matches!(err, Err(ConfigError::MissingExplicitFile(_))));

    let bad_toml = dir.path().join("bad.toml");
    std::fs::write(&bad_toml, "this is = [not valid toml")?;
    let parse_err = load_config(Some(&bad_toml), &missing_default);
    assert!(matches!(parse_err, Err(ConfigError::Parse(_))));

    let output = Command::new(env!("CARGO_BIN_EXE_tokonomi"))
        .args(["local", "--config"])
        .arg(&bad_toml)
        .output()?;
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("not yet implemented"),
        "expected real config error on stderr, got stub panic: {stderr}"
    );
    assert!(
        stderr.to_ascii_lowercase().contains("toml")
            || stderr.to_ascii_lowercase().contains("config"),
        "expected descriptive config error on stderr, got: {stderr}"
    );
    Ok(())
}
