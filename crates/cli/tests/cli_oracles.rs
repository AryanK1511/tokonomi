use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;

use jiff::Timestamp;
use tempfile::TempDir;
use tokonomi_cli::cli::run_cli_with_fetcher;
use tokonomi_cli::config::{ConfigError, load_config};
use tokonomi_cli::pricing_cache::{
    CatalogEndpoints, CatalogFetcher, FETCH_TIMEOUT, FetchOutcome, load_active_catalog,
    refresh_cached_catalog,
};
use tokonomi_core::pricing::lookup_rate_card;

const FIXTURE_LITELLM_JSON: &str = r#"{
  "claude-opus-5-5": {
    "litellm_provider": "anthropic",
    "input_cost_per_token": 0.000015,
    "output_cost_per_token": 0.000075,
    "cache_read_input_token_cost": 0.0000015,
    "cache_creation_input_token_cost": 0.00001875,
    "cache_creation_input_token_cost_above_1hr": 0.00003
  },
  "claude-haiku-5-5": {
    "litellm_provider": "anthropic",
    "input_cost_per_token": 0.000001,
    "output_cost_per_token": 0.000005,
    "cache_read_input_token_cost": 0.0000001,
    "cache_creation_input_token_cost": 0.00000125,
    "cache_creation_input_token_cost_above_1hr": 0.000002
  },
  "gpt-5.2-codex": {
    "litellm_provider": "openai",
    "input_cost_per_token": 0.000002,
    "output_cost_per_token": 0.00001,
    "cache_read_input_token_cost": 0.0000002
  }
}"#;

const FIXTURE_MODELS_DEV_JSON: &str = r#"{
  "google": {
    "models": {
      "gemini-4-neon": {
        "cost": {
          "input": 1.25,
          "output": 10
        }
      }
    }
  }
}"#;

struct RecordedCall {
    url: String,
    etag: Option<String>,
    timeout: Duration,
}

struct MockFetcher {
    litellm: FetchOutcome,
    models_dev: FetchOutcome,
    calls: Mutex<Vec<RecordedCall>>,
}

impl MockFetcher {
    fn new(litellm: FetchOutcome, models_dev: FetchOutcome) -> Self {
        Self {
            litellm,
            models_dev,
            calls: Mutex::new(Vec::new()),
        }
    }

    fn ok_fixtures() -> Self {
        Self::new(
            FetchOutcome::Updated {
                body: FIXTURE_LITELLM_JSON.to_owned(),
                etag: Some("\"litellm-v1\"".to_owned()),
            },
            FetchOutcome::Updated {
                body: FIXTURE_MODELS_DEV_JSON.to_owned(),
                etag: Some("\"mdev-v1\"".to_owned()),
            },
        )
    }

    fn recorded_calls(&self) -> Vec<RecordedCall> {
        self.calls
            .lock()
            .map(|g| {
                g.iter()
                    .map(|c| RecordedCall {
                        url: c.url.clone(),
                        etag: c.etag.clone(),
                        timeout: c.timeout,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

impl CatalogFetcher for MockFetcher {
    fn fetch(&self, url: &str, etag: Option<&str>, timeout: Duration) -> FetchOutcome {
        if let Ok(mut guard) = self.calls.lock() {
            guard.push(RecordedCall {
                url: url.to_owned(),
                etag: etag.map(str::to_owned),
                timeout,
            });
        }
        if url.contains("models.dev") {
            self.models_dev.clone()
        } else {
            self.litellm.clone()
        }
    }
}

fn ts(secs: i64) -> Timestamp {
    Timestamp::from_second(secs).unwrap_or(Timestamp::UNIX_EPOCH)
}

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
    let cfg_path = root.join("config.json");
    let body = serde_json::json!({
        "db_path": root.join("tokonomi.sqlite"),
        "sources": {
            "claude_code": { "projects_dirs": [root.join("claude")] },
            "codex": { "sessions_dirs": [root.join("codex")] },
            "antigravity": { "conversations_dirs": [] }
        },
    });
    std::fs::write(&cfg_path, serde_json::to_string_pretty(&body)?)?;
    Ok(cfg_path)
}

// Covers: R-CLI-1
#[test]
fn tokonomi_local_scans_renders_deterministic_summary_and_supports_no_scan()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let cache_dir = dir.path().join("cache");
    seed_sample_sources(dir.path())?;
    let cfg = write_config(dir.path())?;
    let cfg_str = cfg.to_string_lossy().into_owned();
    let fetcher = MockFetcher::ok_fixtures();
    let now = ts(1_796_810_600);

    let out1 = run_cli_with_fetcher(
        ["tokonomi", "local", "--config", &cfg_str],
        &cache_dir,
        &fetcher,
        now,
    )?;
    assert!(out1.contains("claude_code") || out1.contains("Claude"));
    assert!(out1.contains("codex") || out1.contains("Codex"));
    assert!(out1.contains("unpriced-beta-model"));
    assert!(out1.contains("API-equivalent value"));
    for label in [
        "subscription",
        "roi",
        "estimated api spend",
        "unassigned",
        "actual spend",
        "reported charges",
    ] {
        assert!(!out1.to_lowercase().contains(label), "{out1}");
    }

    let out2 = run_cli_with_fetcher(
        ["tokonomi", "local", "--config", &cfg_str, "--no-scan"],
        &cache_dir,
        &fetcher,
        now,
    )?;
    assert_eq!(out1, out2);
    Ok(())
}

// Covers: R-CLI-2
#[test]
fn tokonomi_local_json_outputs_exact_nanodollars_and_breakdowns()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let cache_dir = dir.path().join("cache");
    seed_sample_sources(dir.path())?;
    let cfg = write_config(dir.path())?;
    let cfg_str = cfg.to_string_lossy().into_owned();
    let fetcher = MockFetcher::ok_fixtures();
    let now = ts(1_796_810_600);

    for group_by in ["tool", "model", "subagent", "day"] {
        let json_str = run_cli_with_fetcher(
            [
                "tokonomi", "local", "--config", &cfg_str, "--json", "--by", group_by,
            ],
            &cache_dir,
            &fetcher,
            now,
        )?;
        let val: serde_json::Value = serde_json::from_str(&json_str)?;
        assert!(
            val.get("cost_nanodollars")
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
    let cache_dir = dir.path().join("cache");
    seed_sample_sources(dir.path())?;
    let cfg = write_config(dir.path())?;
    let cfg_str = cfg.to_string_lossy().into_owned();
    let fetcher = MockFetcher::ok_fixtures();
    let now = ts(1_796_810_600);

    let sub_json = run_cli_with_fetcher(
        [
            "tokonomi",
            "local",
            "--config",
            &cfg_str,
            "--json",
            "--subagents-only",
        ],
        &cache_dir,
        &fetcher,
        now,
    )?;
    let sub_val: serde_json::Value = serde_json::from_str(&sub_json)?;
    assert_eq!(
        sub_val
            .get("cost_nanodollars")
            .and_then(serde_json::Value::as_u64),
        Some(75_000_000)
    );

    let codex_json = run_cli_with_fetcher(
        [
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
        ],
        &cache_dir,
        &fetcher,
        now,
    )?;
    let codex_val: serde_json::Value = serde_json::from_str(&codex_json)?;
    assert_eq!(
        codex_val
            .get("cost_nanodollars")
            .and_then(serde_json::Value::as_u64),
        Some(51_000_000)
    );

    let no_sub_json = run_cli_with_fetcher(
        [
            "tokonomi",
            "local",
            "--config",
            &cfg_str,
            "--json",
            "--month",
            "2026-12",
            "--exclude-subagents",
        ],
        &cache_dir,
        &fetcher,
        now,
    )?;
    let no_sub_val: serde_json::Value = serde_json::from_str(&no_sub_json)?;
    assert_eq!(
        no_sub_val
            .get("cost_nanodollars")
            .and_then(serde_json::Value::as_u64),
        Some(2_301_000_000)
    );
    Ok(())
}

// Covers: R-CLI-4
#[test]
fn config_loading_defaults_and_explicit_missing_invalid_or_unknown_key_json_errors()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let missing_default = dir.path().join("does-not-exist.json");

    let missing_explicit = dir.path().join("explicit-missing.json");
    let err = load_config(Some(&missing_explicit), &missing_default);
    assert!(matches!(err, Err(ConfigError::MissingExplicitFile(_))));

    let valid = dir.path().join("valid.json");
    std::fs::write(&valid, r#"{ "db_path": "/tmp/tokonomi-test.sqlite" }"#)?;
    let loaded = load_config(Some(&valid), &missing_default)?;
    assert_eq!(
        loaded.db_path.as_deref(),
        Some(Path::new("/tmp/tokonomi-test.sqlite"))
    );
    let loaded_default = load_config(None, &valid)?;
    assert_eq!(loaded_default, loaded);

    let bad_json = dir.path().join("bad.json");
    std::fs::write(&bad_json, "{ \"db_path\": ")?;
    let unknown_key = dir.path().join("unknown.json");
    std::fs::write(&unknown_key, r#"{ "db_pth": "/tmp/x.sqlite" }"#)?;
    for path in [&bad_json, &unknown_key] {
        assert!(matches!(
            load_config(Some(path), &missing_default),
            Err(ConfigError::Parse(_))
        ));
        assert!(matches!(
            load_config(None, path),
            Err(ConfigError::Parse(_))
        ));

        let output = Command::new(env!("CARGO_BIN_EXE_tokonomi"))
            .args(["local", "--config"])
            .arg(path)
            .output()?;
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !stderr.contains("not yet implemented"),
            "expected real config error on stderr, got stub panic: {stderr}"
        );
        assert!(
            stderr.to_ascii_lowercase().contains("config"),
            "expected descriptive config error on stderr, got: {stderr}"
        );
    }
    Ok(())
}

// Covers: R-INT-9
#[test]
fn cli_has_no_account_command() -> Result<(), Box<dyn std::error::Error>> {
    let cache = TempDir::new()?;
    let fetcher = MockFetcher::ok_fixtures();
    let run = |command| {
        run_cli_with_fetcher(
            ["tokonomi", command],
            cache.path(),
            &fetcher,
            ts(1_796_810_600),
        )
    };
    let help = run("--help")?;
    assert!(!help.contains("account"), "{help}");
    let error = run("account").expect_err("account is not a coding tool command");
    assert!(error.to_string().contains("unknown subcommand"), "{error}");
    Ok(())
}

// Covers: R-CLI-2 R-CFG-43 R-BILL-9
#[test]
fn tokonomi_local_ignores_retired_settings_and_counts_both_tools()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let cache_dir = dir.path().join("cache");
    seed_sample_sources(dir.path())?;
    let cfg = write_config(dir.path())?;
    let mut config: serde_json::Value = serde_json::from_slice(&std::fs::read(&cfg)?)?;
    config["subscriptions"] = serde_json::json!([
        {"id":"excluded","provider":"anthropic","plan":"ultra","include_in_roi":false},
        {"id":"included","provider":"openai","plan":"pro_100","price_usd":20}
    ]);
    config["usage_mappings"] = serde_json::json!([
        {"tool":"claude_code","subscription_id":"excluded"},
        {"tool":"codex","subscription_id":"included"}
    ]);
    std::fs::write(&cfg, serde_json::to_vec(&config)?)?;
    let cfg_str = cfg.to_string_lossy().into_owned();
    let fetcher = MockFetcher::ok_fixtures();
    let json_str = run_cli_with_fetcher(
        [
            "tokonomi", "local", "--config", &cfg_str, "--json", "--by", "tool",
        ],
        &cache_dir,
        &fetcher,
        "2026-12-09T13:00:00Z".parse()?,
    )?;
    let val: serde_json::Value = serde_json::from_str(&json_str)?;
    for key in [
        "overall",
        "subscriptions",
        "estimated_api_spend_usd",
        "estimated_api_spend_nanodollars",
        "unknown_billing_tokens",
        "unassigned_tokens",
    ] {
        assert!(val.get(key).is_none(), "{key}: {val}");
    }
    assert!(val["actual_spend_nanodollars"].is_null());
    assert!(
        val["cost_nanodollars"]
            .as_u64()
            .is_some_and(|cost| cost > 0)
    );
    let rows = val["breakdowns"].as_array().ok_or("breakdowns")?;
    for tool in ["claude_code", "codex"] {
        let row = rows
            .iter()
            .find(|r| r["key"] == tool)
            .ok_or("missing tool usage")?;
        assert!(row.get("plan_price_nanodollars").is_none());
        assert!(row.get("roi_bps").is_none());
    }
    Ok(())
}

// Covers: R-CLI-3 R-TIME-2 R-BILL-9
#[test]
fn local_calendar_uses_config_zone_and_filters_all_totals() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = TempDir::new()?;
    let root = dir.path();
    let claude = root.join("claude/project");
    std::fs::create_dir_all(&claude)?;
    let log=[
        ("2026-11-01T03:59:59Z",1),
        ("2026-11-01T04:00:00Z",2),
        ("2026-12-01T04:59:59Z",4),
        ("2026-12-01T05:00:00Z",8)
    ].map(|(ts,count)|serde_json::json!({
        "type":"assistant","sessionId":"one","requestId":ts,"timestamp":ts,
        "message":{"id":ts,"role":"assistant","model":"claude-haiku-5-5","usage":{"input_tokens":count*1000000,"output_tokens":0}}
    }).to_string()).join("\n");
    std::fs::write(claude.join("one.jsonl"), format!("{log}\n"))?;
    let cfg = write_config(root)?;
    let mut config: serde_json::Value = serde_json::from_slice(&std::fs::read(&cfg)?)?;
    let fetcher = MockFetcher::ok_fixtures();
    for (zone, expected) in [(None, 3_000_000), (Some("America/Toronto"), 6_000_000)] {
        config["reporting_time_zone"] = serde_json::json!(zone);
        std::fs::write(&cfg, serde_json::to_vec(&config)?)?;
        let run = |filter: &[&str]| -> Result<serde_json::Value, Box<dyn std::error::Error>> {
            let report = run_cli_with_fetcher(
                [
                    "tokonomi",
                    "local",
                    "--config",
                    cfg.to_str().ok_or("config path")?,
                    "--month",
                    "2026-11",
                    "--by",
                    "day",
                    "--json",
                ]
                .into_iter()
                .chain(filter.iter().copied()),
                &root.join("cache"),
                &fetcher,
                "2026-12-15T00:00:00Z".parse()?,
            )?;
            Ok(serde_json::from_str(&report)?)
        };
        let data = run(&[])?;
        assert_eq!(data["total_token_count"], expected);
        assert_eq!(data["breakdowns"][0]["key"], "2026-11-01");
        if zone.is_some() {
            assert_eq!(data["breakdowns"][1]["key"], "2026-11-30");
        }
        let filtered = run(&["--tool", "codex"])?;
        assert_eq!(filtered["total_token_count"], 0);
        assert_eq!(filtered["cost_nanodollars"], 0);
    }
    Ok(())
}

// Covers: R-CLI-5
#[test]
fn pricing_auto_refresh_respects_ttl_etag_timeout_partial_updates_and_corrupt_fallback()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let cache_dir = dir.path().join("cache");
    let endpoints = CatalogEndpoints::default();
    let t0 = ts(1_796_800_000);

    let f1 = MockFetcher::ok_fixtures();
    let s1 = refresh_cached_catalog(&cache_dir, &endpoints, &f1, t0, false)?;
    assert!(s1.litellm_updated);
    assert!(s1.models_dev_updated);
    assert!(s1.any_succeeded);
    let calls1 = f1.recorded_calls();
    assert_eq!(calls1.len(), 2);
    for call in &calls1 {
        assert_eq!(call.timeout, FETCH_TIMEOUT);
        assert_eq!(call.etag, None);
    }

    let f_fresh = MockFetcher::ok_fixtures();
    let s_fresh =
        refresh_cached_catalog(&cache_dir, &endpoints, &f_fresh, ts(1_796_803_600), false)?;
    assert!(!s_fresh.litellm_updated);
    assert!(!s_fresh.models_dev_updated);
    assert_eq!(f_fresh.recorded_calls().len(), 0);

    let t_stale = ts(1_796_800_000 + 25 * 3600);
    let f_304 = MockFetcher::new(FetchOutcome::NotModified, FetchOutcome::NotModified);
    let s_304 = refresh_cached_catalog(&cache_dir, &endpoints, &f_304, t_stale, false)?;
    assert!(s_304.any_succeeded);
    let calls_304 = f_304.recorded_calls();
    assert_eq!(calls_304.len(), 2);
    assert!(
        calls_304
            .iter()
            .any(|c| c.etag.as_deref() == Some("\"litellm-v1\""))
    );
    assert!(
        calls_304
            .iter()
            .any(|c| c.etag.as_deref() == Some("\"mdev-v1\""))
    );

    let f_after_304 = MockFetcher::ok_fixtures();
    let _ = refresh_cached_catalog(
        &cache_dir,
        &endpoints,
        &f_after_304,
        ts(1_796_800_000 + 26 * 3600),
        false,
    )?;
    assert_eq!(f_after_304.recorded_calls().len(), 0);

    let updated_litellm = r#"{
      "claude-opus-5-5": {
        "litellm_provider": "anthropic",
        "input_cost_per_token": 0.00002,
        "output_cost_per_token": 0.00008
      }
    }"#;
    let f_partial = MockFetcher::new(
        FetchOutcome::Updated {
            body: updated_litellm.to_owned(),
            etag: Some("\"litellm-v2\"".to_owned()),
        },
        FetchOutcome::Failed("timeout".to_owned()),
    );
    let s_partial = refresh_cached_catalog(
        &cache_dir,
        &endpoints,
        &f_partial,
        ts(1_796_800_000 + 60 * 3600),
        false,
    )?;
    assert!(s_partial.litellm_updated);
    assert!(!s_partial.models_dev_updated);
    assert!(s_partial.any_succeeded);

    let active = load_active_catalog(&cache_dir);
    assert_eq!(
        lookup_rate_card("claude-opus-5-5", &active).map(|c| c.base.input_micro_per_mtok),
        Some(20_000_000)
    );
    assert_eq!(
        lookup_rate_card("gemini-4-neon", &active).map(|c| c.base.input_micro_per_mtok),
        Some(1_250_000)
    );

    seed_sample_sources(dir.path())?;
    let cfg = write_config(dir.path())?;
    let cfg_str = cfg.to_string_lossy().into_owned();
    for entry in std::fs::read_dir(&cache_dir)? {
        let path = entry?.path();
        if path.is_file() {
            std::fs::write(path, "{corrupt json")?;
        }
    }
    let f_offline = MockFetcher::new(
        FetchOutcome::Failed("offline".to_owned()),
        FetchOutcome::Failed("offline".to_owned()),
    );
    let out = run_cli_with_fetcher(
        ["tokonomi", "local", "--config", &cfg_str],
        &cache_dir,
        &f_offline,
        ts(1_796_800_000 + 100 * 3600),
    )?;
    assert!(out.contains("Tokonomi Local Summary"));
    assert!(out.contains("unpriced events"));
    assert!(load_active_catalog(&cache_dir).models.is_empty());
    Ok(())
}

// Covers: R-CLI-6
#[test]
fn pricing_update_bypasses_ttl_and_errors_with_internet_guidance_when_all_fail()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let cache_dir = dir.path().join("cache");
    let t0 = ts(1_796_800_000);

    let f_ok = MockFetcher::ok_fixtures();
    let msg = run_cli_with_fetcher(["tokonomi", "pricing", "update"], &cache_dir, &f_ok, t0)?;
    assert!(!msg.is_empty());
    assert_eq!(f_ok.recorded_calls().len(), 2);

    let f_force = MockFetcher::new(FetchOutcome::NotModified, FetchOutcome::NotModified);
    let _ = run_cli_with_fetcher(
        ["tokonomi", "pricing", "update"],
        &cache_dir,
        &f_force,
        ts(1_796_800_060),
    )?;
    assert_eq!(f_force.recorded_calls().len(), 2);

    let f_fail = MockFetcher::new(
        FetchOutcome::Failed("dns error".to_owned()),
        FetchOutcome::Failed("timeout".to_owned()),
    );
    let err = match run_cli_with_fetcher(
        ["tokonomi", "pricing", "update"],
        &cache_dir,
        &f_fail,
        ts(1_796_800_120),
    ) {
        Ok(out) => return Err(format!("expected error when both sources fail, got: {out}").into()),
        Err(err) => err,
    };
    let err_msg = err.to_string().to_ascii_lowercase();
    assert!(
        err_msg.contains("internet") && err_msg.contains("tokonomi pricing update"),
        "expected actionable internet/re-run guidance, got: {err_msg}"
    );

    let preserved = load_active_catalog(&cache_dir);
    assert!(lookup_rate_card("claude-opus-5-5", &preserved).is_some());
    assert!(lookup_rate_card("gemini-4-neon", &preserved).is_some());
    Ok(())
}

// Covers: R-API-21
#[test]
fn refresh_cycle_tracks_each_source_and_publishes_new_prices()
-> Result<(), Box<dyn std::error::Error>> {
    use tokonomi_cli::pricing_cache::PricingRefresh;
    let dir = TempDir::new()?;
    let ok = MockFetcher::ok_fixtures();
    let mut cycle = PricingRefresh::load(dir.path());
    assert!(cycle.catalog().models.is_empty());
    let partial = MockFetcher::new(ok.litellm.clone(), FetchOutcome::Failed("offline".into()));
    assert_eq!(cycle.refresh_due(ts(0), &partial), Duration::from_secs(60));
    assert!(lookup_rate_card("claude-opus-5-5", &cycle.catalog()).is_some());
    assert_eq!(cycle.refresh_due(ts(60), &ok), Duration::from_secs(86340));
    assert_eq!(ok.recorded_calls().len(), 1);
    assert!(ok.recorded_calls()[0].url.contains("models.dev"));
    let mut cycle = PricingRefresh::load(dir.path());
    assert_eq!(cycle.catalog(), load_active_catalog(dir.path()));
    assert_eq!(cycle.refresh_due(ts(86399), &ok), Duration::from_secs(1));
    assert_eq!(ok.recorded_calls().len(), 1);
    let update = MockFetcher::new(
        FetchOutcome::Updated {
            body: FIXTURE_LITELLM_JSON.replace("0.000015", "0.000025"),
            etag: None,
        },
        FetchOutcome::NotModified,
    );
    assert_eq!(
        cycle.refresh_due(ts(86400), &update),
        Duration::from_secs(60)
    );
    assert_eq!(update.recorded_calls().len(), 1);
    assert_eq!(
        lookup_rate_card("claude-opus-5-5", &cycle.catalog()).map(|c| c.base.input_micro_per_mtok),
        Some(25_000_000)
    );
    assert_eq!(cycle.catalog(), load_active_catalog(dir.path()));
    Ok(())
}

// Covers: R-API-21
#[test]
fn refresh_cycle_retains_stale_prices_and_resets_capped_backoff()
-> Result<(), Box<dyn std::error::Error>> {
    use tokonomi_cli::pricing_cache::PricingRefresh;
    let dir = TempDir::new()?;
    let ok = MockFetcher::ok_fixtures();
    let fail = MockFetcher::new(
        FetchOutcome::Failed("offline".into()),
        FetchOutcome::Failed("offline".into()),
    );
    let mut cycle = PricingRefresh::load(dir.path());
    assert_eq!(cycle.refresh_due(ts(0), &ok), Duration::from_secs(86400));
    let original = cycle.catalog();
    let mut now = 86400;
    for delay in [60, 120, 240, 480, 960, 1920, 3600, 3600] {
        assert_eq!(cycle.refresh_due(ts(now), &fail).as_secs(), delay);
        assert_eq!(cycle.catalog(), original);
        now += i64::try_from(delay)?;
    }
    assert_eq!(cycle.refresh_due(ts(now), &ok).as_secs(), 86400);
    assert_eq!(cycle.refresh_due(ts(now + 86400), &fail).as_secs(), 60);
    Ok(())
}

// Covers: R-CLI-1
// Covers: R-CLI-2
#[test]
fn auto_review_estimates_are_labeled_and_keep_the_original_model()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    seed_sample_sources(dir.path())?;
    let log = dir.path().join("codex/2026/12/09/rollout-1.jsonl");
    std::fs::write(
        &log,
        std::fs::read_to_string(&log)?.replace("gpt-5.2-codex", "codex-auto-review"),
    )?;
    let cfg = write_config(dir.path())?;
    let cfg = cfg.to_string_lossy();
    let cache = dir.path().join("cache");
    let fetcher = MockFetcher::new(
        FetchOutcome::Updated {
            body: FIXTURE_LITELLM_JSON.replace("gpt-5.2-codex", "gpt-5.6-luna"),
            etag: None,
        },
        FetchOutcome::Failed("offline".into()),
    );
    let args = [
        "tokonomi", "local", "--config", &cfg, "--tool", "codex", "--by", "model",
    ];
    let text = run_cli_with_fetcher(args, &cache, &fetcher, ts(1_796_810_600))?;
    assert!(
        text.contains("Estimated") && text.contains("gpt-5.6-luna"),
        "{text}"
    );
    let out = run_cli_with_fetcher(
        args.into_iter().chain(["--json"]),
        &cache,
        &fetcher,
        ts(1_796_810_600),
    )?;
    let v: serde_json::Value = serde_json::from_str(&out)?;
    assert_eq!(v["auto_review_estimates"]["gpt-5.6-luna"], 1);
    assert_eq!(v["unpriced_events"], 0);
    assert_eq!(v["breakdowns"][0]["isFallback"], true);
    assert_eq!(v["breakdowns"][0]["key"], "codex-auto-review");
    assert_eq!(v["cost_nanodollars"], 51_000_000);
    Ok(())
}

// Covers: R-INT-3 R-INT-5 R-MAN-1 R-MAN-4 R-CLI-3 R-DISC-1 R-HIST-2 R-INIT-6
#[test]
fn portable_fourth_tool_traverses_cli_and_keeps_history_when_disabled()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    let definition = root.join("integrations/fourth");
    let source = root.join("selected");
    std::fs::create_dir_all(&definition)?;
    std::fs::create_dir_all(&source)?;
    std::fs::write(
        definition.join("manifest.json"),
        include_str!("../../integrations/tests/fixtures/fourth/manifest.json"),
    )?;
    let logs = include_str!("../../integrations/tests/fixtures/fourth/log.jsonl");
    let path = source.join("active.jsonl");
    std::fs::write(&path, logs.trim_end())?;
    std::fs::write(root.join("outside.jsonl"), logs.replace("r1", "outside"))?;
    let config = root.join("config.json");
    let save = |enabled: bool| {
        std::fs::write(&config,serde_json::json!({
    "db_path":root.join("store.db"),"sources":{"fourth":{"dirs":[source],"enabled":enabled}},
    "model_aliases":{"short":"gpt-5.2-codex"},
    "pricing_overrides":{"gpt-5.2-codex":{"base":{
        "input_micro_per_mtok":1000000,"output_micro_per_mtok":2000000,
        "cache_read_micro_per_mtok":100000,"cache_write_5m_micro_per_mtok":0,
        "cache_write_1h_micro_per_mtok":0,"thinking_micro_per_mtok":2000000
    }}}
 }).to_string())
    };
    let run = || -> Result<serde_json::Value, Box<dyn std::error::Error>> {
        Ok(serde_json::from_str(&run_cli_with_fetcher(
            [
                "tokonomi",
                "local",
                "--config",
                config.to_str().ok_or("config")?,
                "--tool",
                "fourth",
                "--by",
                "model",
                "--json",
            ],
            &root.join("cache"),
            &MockFetcher::ok_fixtures(),
            ts(1796810600),
        )?)?)
    };
    save(true)?;
    for _ in 0..2 {
        let report = run()?;
        assert_eq!(report["total_token_count"], 27);
        assert_eq!(report["cost_nanodollars"], 28300);
        assert_eq!(report["total_events"], 1);
        assert!(report["breakdowns"].to_string().contains("short"));
    }
    save(false)?;
    std::fs::write(&path, logs)?;
    assert_eq!(run()?["total_events"], 1);
    save(true)?;
    let report = run()?;
    assert_eq!(report["total_events"], 2);
    assert_eq!(report["cost_nanodollars"], 44300);
    Ok(())
}

#[path = "contracts/calculations.rs"]
mod calculations;
