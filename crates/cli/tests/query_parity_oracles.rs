use std::collections::BTreeMap;
use std::process::Command;
use std::sync::{Arc, Mutex};

use axum::body::{Body, to_bytes};
use axum::http::Request;
use jiff::Timestamp;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent};
use tokonomi_core::pricing::{ModelRates, PriceCatalog, RateCard, TierMode};
use tokonomi_core::progress::{CollectionProgress, SourceCounts, StageStatus, ToolProgress};
use tokonomi_core::trace::encode_chunk;
use tokonomi_hub::{Clock, HubState, router};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

#[derive(Debug)]
struct FixedClock(i64);

impl Clock for FixedClock {
    fn now_us(&self) -> i64 {
        self.0
    }
}

struct MultiMachineFixture {
    _dir: TempDir,
    state: HubState,
    base_url: String,
    owner_cookie: String,
    local_machine_id: String,
    remote_machine_id: String,
    analytics_token: String,
    traces_token: String,
    analytics_token_id: String,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    server: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for MultiMachineFixture {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(handle) = self.server.take() {
            handle.abort();
        }
    }
}

fn rate_card(input: u64, output: u64) -> RateCard {
    RateCard {
        base: ModelRates {
            input_micro_per_mtok: input,
            output_micro_per_mtok: output,
            thinking_micro_per_mtok: output,
            cache_read_micro_per_mtok: input / 10,
            cache_write_5m_micro_per_mtok: input,
            cache_write_1h_micro_per_mtok: input,
        },
        above_200k: None,
        tier_mode: TierMode::WholeRequest,
    }
}

fn sample_catalog() -> TestResult<PriceCatalog> {
    let mut models = BTreeMap::new();
    models.insert(
        "claude-sonnet-4-5".to_owned(),
        rate_card(3_000_000, 15_000_000),
    );
    models.insert("gpt-5.2-codex".to_owned(), rate_card(2_000_000, 10_000_000));
    Ok(PriceCatalog {
        generated_at: Timestamp::from_microsecond(1_760_000_000_000_000)?,
        models,
    })
}

struct EventSpec<'a> {
    event_id: &'a str,
    tool: Tool,
    model: &'a str,
    provider: Option<&'a str>,
    session_id: &'a str,
    parent_session_id: Option<&'a str>,
    project: Option<&'a str>,
    ts_us: i64,
    input_tokens: u64,
    output_tokens: u64,
    actual_spend_nanodollars: Option<u64>,
}

fn make_event(spec: EventSpec<'_>) -> TestResult<UsageEvent> {
    Ok(UsageEvent {
        event_id: spec.event_id.to_owned(),
        tool: spec.tool,
        model: spec.model.to_owned(),
        session_id: spec.session_id.to_owned(),
        is_subagent: spec.parent_session_id.is_some(),
        subagent_id: spec.parent_session_id.map(|_| "worker-1".to_owned()),
        timestamp: Timestamp::from_microsecond(spec.ts_us)?,
        tokens: TokenCounts {
            input_tokens: spec.input_tokens,
            output_tokens: spec.output_tokens,
            thinking_tokens: 0,
            cache_read_tokens: 100,
            cache_write_5m_tokens: 0,
            cache_write_1h_tokens: 0,
        },
        project: spec.project.map(str::to_owned),
        parent_session_id: spec.parent_session_id.map(str::to_owned),
        provider: spec.provider.map(str::to_owned),
        response_hash: None,
        actual_spend_nanodollars: spec.actual_spend_nanodollars,
        billing_observed_us: None,
    })
}

async fn build_multi_machine_fixture() -> TestResult<MultiMachineFixture> {
    let dir = TempDir::new()?;
    let now_us = 1_760_000_000_000_000_i64;
    let db_path = dir.path().join("tokonomi.sqlite");
    let state = HubState::open(
        &db_path,
        Arc::new(FixedClock(now_us)),
        Arc::new(Mutex::new(Vec::<u8>::new())),
    )?
    .with_price_catalog(sample_catalog()?);

    let local_id = state.local_machine_id().to_owned();
    state.update_local_machine_seen("macbook-local", "macos", "aarch64", "0.1.0", now_us)?;

    let app = router(state.clone());

    // Create Hub Owner & Browser Session cookie (exact dashboard identity).
    let setup_code = state.issue_setup_code()?;
    let setup_req = Request::post("/api/v1/auth/setup")
        .header("content-type", "application/json")
        .header("x-tokonomi-request", "1")
        .body(Body::from(
            json!({
                "setup_code": setup_code,
                "name": "Owner",
                "email": "owner@example.test",
                "password": "Localpass1"
            })
            .to_string(),
        ))?;
    let setup_res = app.clone().oneshot(setup_req).await?;
    assert_eq!(setup_res.status(), 201);
    let owner_cookie = setup_res
        .headers()
        .get("set-cookie")
        .ok_or("missing set-cookie")?
        .to_str()?
        .split(';')
        .next()
        .ok_or("empty cookie")?
        .to_owned();

    // Enroll a remote machine.
    let join = state.create_join_token(None)?;
    let enroll_req = Request::post("/api/v1/agent/enroll")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({
                "join_token": join.join_token,
                "hostname": "linux-remote",
                "os": "linux",
                "arch": "x86_64",
                "agent_version": "0.1.0"
            })
            .to_string(),
        ))?;
    let enroll_res = app.clone().oneshot(enroll_req).await?;
    assert_eq!(enroll_res.status(), 201);
    let enroll_body: Value =
        serde_json::from_slice(&to_bytes(enroll_res.into_body(), 1024 * 1024).await?)?;
    let remote_id = enroll_body["machine_id"]
        .as_str()
        .ok_or("missing remote machine_id")?
        .to_owned();

    // Populate multi-Machine usage across tools, projects, providers, subagents, charges, and unpriced models.
    let local_events = vec![
        make_event(EventSpec {
            event_id: "ev-local-root",
            tool: Tool::ClaudeCode,
            model: "claude-sonnet-4-5",
            provider: Some("anthropic"),
            session_id: "sess-local-1",
            parent_session_id: None,
            project: Some("github.com/org/tokonomi"),
            ts_us: now_us - 3_600_000_000,
            input_tokens: 4_000,
            output_tokens: 1_000,
            actual_spend_nanodollars: Some(25_000_000),
        })?,
        make_event(EventSpec {
            event_id: "ev-local-sub",
            tool: Tool::ClaudeCode,
            model: "claude-sonnet-4-5",
            provider: Some("anthropic"),
            session_id: "sess-local-1-sub",
            parent_session_id: Some("sess-local-1"),
            project: Some("github.com/org/tokonomi"),
            ts_us: now_us - 3_500_000_000,
            input_tokens: 2_000,
            output_tokens: 500,
            actual_spend_nanodollars: None,
        })?,
        make_event(EventSpec {
            event_id: "ev-local-unpriced",
            tool: Tool::Codex,
            model: "mystery-unpriced-model",
            provider: Some("openai"),
            session_id: "sess-local-2",
            parent_session_id: None,
            project: Some("github.com/org/other-app"),
            ts_us: now_us - 1_800_000_000,
            input_tokens: 1_500,
            output_tokens: 400,
            actual_spend_nanodollars: None,
        })?,
    ];
    let remote_events = vec![make_event(EventSpec {
        event_id: "ev-remote-1",
        tool: Tool::Codex,
        model: "gpt-5.2-codex",
        provider: Some("openai"),
        session_id: "sess-remote-1",
        parent_session_id: None,
        project: Some("github.com/org/tokonomi"),
        ts_us: now_us - 7_200_000_000,
        input_tokens: 5_000,
        output_tokens: 2_000,
        actual_spend_nanodollars: Some(40_000_000),
    })?];
    state.store().ingest_events(&local_id, &local_events)?;
    state.store().ingest_events(&remote_id, &remote_events)?;
    state
        .store()
        .record_plan_usage(&[tokonomi_store::PlanUsage::new(
            Tool::Codex,
            300,
            now_us / 1_000_000 - 5,
            now_us / 1_000_000 + 60,
            4125,
        )
        .ok_or("sample")?])?;

    // Add indexed Trace chunks on the local session containing a transcript-only phrase.
    let raw_trace = concat!(
        r#"{"type":"user","timestamp":"2025-10-09T07:53:20Z","message":{"role":"user","content":"Debug authentication-spike-sentinel across machines"}}"#,
        "\n",
        r#"{"type":"assistant","timestamp":"2025-10-09T07:53:25Z","message":{"role":"assistant","model":"claude-sonnet-4-5","content":"Inspected authentication-spike-sentinel root cause."}}"#,
        "\n"
    );
    let encoded = encode_chunk(raw_trace.as_bytes())?;
    let source_hash = "b".repeat(64);
    state.store().put_trace_chunk(
        &tokonomi_store::hub::LocalFsBlobStore::new(dir.path()),
        &tokonomi_store::hub::ChunkUpload {
            machine_id: local_id.clone(),
            tool: Tool::ClaudeCode,
            session_id: "sess-local-1".to_owned(),
            source_hash,
            seq: 0,
            sha256: encoded.sha256,
            compressed: encoded.compressed,
            parser_version: 1,
        },
    )?;
    state.reindex_traces()?;

    // Publish local progress so `/api/v1/progress` has active data.
    let mut tools = BTreeMap::new();
    tools.insert(
        Tool::ClaudeCode,
        ToolProgress {
            usage: SourceCounts {
                processed: 2,
                total: 2,
            },
            capture: SourceCounts {
                processed: 1,
                total: 1,
            },
            usage_sync: Some(StageStatus::Idle),
            trace_sync: Some(StageStatus::Idle),
        },
    );
    state.update_local_progress(CollectionProgress { tools });

    // Create both scoped query tokens.
    let analytics = state.create_query_token(Some("agent-analytics"), false)?;
    let traces = state.create_query_token(Some("agent-traces"), true)?;

    // Start a real TCP Hub server on loopback so we test real HTTP + CurlQueryTransport end-to-end.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let serve_app = router(state.clone());
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, serve_app)
            .with_graceful_shutdown(async {
                let _ = rx.await;
            })
            .await;
    });

    Ok(MultiMachineFixture {
        _dir: dir,
        state,
        base_url: format!("http://{addr}"),
        owner_cookie,
        local_machine_id: local_id,
        remote_machine_id: remote_id,
        analytics_token: analytics.token,
        traces_token: traces.token,
        analytics_token_id: analytics.token_id,
        shutdown: Some(tx),
        server: Some(server),
    })
}

async fn dashboard_get(fixture: &MultiMachineFixture, path_and_query: &str) -> TestResult<Value> {
    let app = router(fixture.state.clone());
    let req = Request::get(path_and_query)
        .header("cookie", &fixture.owner_cookie)
        .body(Body::empty())?;
    let res = app.oneshot(req).await?;
    assert_eq!(
        res.status(),
        200,
        "dashboard GET {path_and_query} failed with {}",
        res.status()
    );
    let bytes = to_bytes(res.into_body(), 4 * 1024 * 1024).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

fn run_bin(home: &std::path::Path, args: &[&str]) -> TestResult<std::process::Output> {
    let bin = env!("CARGO_BIN_EXE_tokonomi");
    let out = Command::new(bin)
        .args(args)
        .env("HOME", home)
        .env_remove("TOKONOMI_QUERY_TOKEN")
        .env_remove("TOKONOMI_HUB_URL")
        .output()?;
    Ok(out)
}

fn run_bin_json(home: &std::path::Path, args: &[&str]) -> TestResult<Value> {
    let out = run_bin(home, args)?;
    assert!(
        out.status.success(),
        "expected success for {:?}, stderr={}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.stderr.is_empty(),
        "expected clean stderr for JSON command {:?}, got: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(serde_json::from_slice(&out.stdout)?)
}

// Covers: R-QRY-1 R-QRY-5 R-QRY-6 R-POL-11 R-PLAN-8
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn query_cli_matches_dashboard_api_across_machines_and_enforces_scopes() -> TestResult {
    let fixture = build_multi_machine_fixture().await?;
    let cli_home = TempDir::new()?;

    // Help includes `query` and `hub query-token`.
    let help = run_bin(cli_home.path(), &["--help"])?;
    assert!(help.status.success());
    let help_text = String::from_utf8(help.stdout)?;
    assert!(help_text.contains("query"));
    assert!(help_text.contains("hub query-token"));

    // 1. Overview parity (multi-Machine, custom Reporting Time Zone, range=7d).
    let dash_overview = dashboard_get(
        &fixture,
        "/api/v1/overview?range=7d&time_zone=America%2FNew_York",
    )
    .await?;
    let cli_overview = run_bin_json(
        cli_home.path(),
        &[
            "query",
            "overview",
            "--hub",
            &fixture.base_url,
            "--token",
            &fixture.analytics_token,
            "--range",
            "7d",
            "--time-zone",
            "America/New_York",
            "--json",
        ],
    )?;
    assert_eq!(cli_overview, dash_overview);

    // Confirm `tokonomi query` did NOT create local SQLite or config files.
    assert!(
        !cli_home
            .path()
            .join(".config/tokonomi/config.json")
            .exists()
    );
    assert!(
        !cli_home
            .path()
            .join(".local/share/tokonomi/tokonomi.sqlite")
            .exists()
    );

    // 2. Attribution parity across all 7 dimensions.
    for dim in [
        "project", "machine", "tool", "model", "provider", "subagent", "day",
    ] {
        let dash = dashboard_get(
            &fixture,
            &format!("/api/v1/attribution?by={dim}&range=7d&time_zone=America%2FNew_York"),
        )
        .await?;
        let cli = run_bin_json(
            cli_home.path(),
            &[
                "query",
                "usage",
                "--hub",
                &fixture.base_url,
                "--token",
                &fixture.analytics_token,
                "--by",
                dim,
                "--range",
                "7d",
                "--time-zone",
                "America/New_York",
                "--json",
            ],
        )?;
        assert_eq!(cli["group_by"], dash["group_by"]);
        assert_eq!(cli["range"], dash["range"]);
        assert_eq!(
            cli["total_cost_nanodollars"],
            dash["total_cost_nanodollars"]
        );
        assert_eq!(cli["total_tokens"], dash["total_tokens"]);
        assert_eq!(cli["rows"], dash["rows"]);
        assert_eq!(cli["truncated"], json!(false));
    }

    // 3. Pagination & truncation indicator on bounded attribution output.
    let page1 = run_bin_json(
        cli_home.path(),
        &[
            "query",
            "usage",
            "--hub",
            &fixture.base_url,
            "--token",
            &fixture.analytics_token,
            "--by",
            "project",
            "--range",
            "7d",
            "--limit",
            "1",
            "--offset",
            "0",
            "--json",
        ],
    )?;
    assert_eq!(page1["total_rows"], json!(2));
    assert_eq!(page1["returned_rows"], json!(1));
    assert_eq!(page1["truncated"], json!(true));
    assert_eq!(page1["rows"].as_array().map(Vec::len), Some(1));

    let page2 = run_bin_json(
        cli_home.path(),
        &[
            "query",
            "usage",
            "--hub",
            &fixture.base_url,
            "--token",
            &fixture.analytics_token,
            "--by",
            "project",
            "--range",
            "7d",
            "--limit",
            "1",
            "--offset",
            "1",
            "--json",
        ],
    )?;
    assert_eq!(page2["returned_rows"], json!(1));
    assert_eq!(page2["truncated"], json!(false));

    // 4. Projects alias + search filter.
    let projects = run_bin_json(
        cli_home.path(),
        &[
            "query",
            "projects",
            "--hub",
            &fixture.base_url,
            "--token",
            &fixture.analytics_token,
            "--range",
            "7d",
            "--search",
            "other-app",
            "--json",
        ],
    )?;
    assert_eq!(projects["returned_rows"], json!(1));
    assert_eq!(
        projects["rows"][0]["key"],
        json!("github.com/org/other-app")
    );

    // 5. Billing parity (charges vs API-equivalent value + unavailable amount check).
    let cli_billing = run_bin_json(
        cli_home.path(),
        &[
            "query",
            "billing",
            "--hub",
            &fixture.base_url,
            "--token",
            &fixture.analytics_token,
            "--range",
            "7d",
            "--time-zone",
            "America/New_York",
            "--json",
        ],
    )?;
    assert_eq!(
        cli_billing["api_equivalent_nanodollars"],
        dash_overview["cost_nanodollars"]
    );
    assert_eq!(
        cli_billing["reported_charges_nanodollars"],
        dash_overview["actual_spend_nanodollars"]
    );
    assert_eq!(
        cli_billing["reported_charges_nanodollars"],
        json!("65000000")
    );
    assert_eq!(cli_billing["unpriced_events"], json!(1));
    assert_eq!(
        cli_billing["unpriced_models"],
        json!(["mystery-unpriced-model"])
    );

    // Filter to unpriced tool-only session where Reported Charges are unavailable (`null`).
    let cli_billing_unavailable = run_bin_json(
        cli_home.path(),
        &[
            "query",
            "billing",
            "--hub",
            &fixture.base_url,
            "--token",
            &fixture.analytics_token,
            "--range",
            "7d",
            "--model",
            "mystery-unpriced-model",
            "--json",
        ],
    )?;
    assert_eq!(
        cli_billing_unavailable["reported_charges_nanodollars"],
        Value::Null
    );
    assert_eq!(cli_billing_unavailable["unpriced_events"], json!(1));

    // 6. Sessions list & Session detail parity (including bucket drill-down).
    let dash_sessions = dashboard_get(&fixture, "/api/v1/sessions?range=7d&measure=cost").await?;
    let cli_sessions = run_bin_json(
        cli_home.path(),
        &[
            "query",
            "sessions",
            "--hub",
            &fixture.base_url,
            "--token",
            &fixture.analytics_token,
            "--range",
            "7d",
            "--measure",
            "cost",
            "--json",
        ],
    )?;
    assert_eq!(cli_sessions["total"], dash_sessions["total"]);
    assert_eq!(cli_sessions["sessions"], dash_sessions["sessions"]);

    let dash_detail = dashboard_get(
        &fixture,
        &format!("/api/v1/sessions/{}/sess-local-1", fixture.local_machine_id),
    )
    .await?;
    let cli_detail = run_bin_json(
        cli_home.path(),
        &[
            "query",
            "session",
            &fixture.local_machine_id,
            "sess-local-1",
            "--hub",
            &fixture.base_url,
            "--token",
            &fixture.analytics_token,
            "--json",
        ],
    )?;
    assert_eq!(cli_detail["session"], dash_detail["session"]);
    assert_eq!(cli_detail["tree"], dash_detail["tree"]);
    assert_eq!(cli_detail["steps"], dash_detail["steps"]);

    // 7. Machines, Progress, and Integrations parity.
    let dash_machines = dashboard_get(&fixture, "/api/v1/machines?range=7d").await?;
    let cli_machines = run_bin_json(
        cli_home.path(),
        &[
            "query",
            "machines",
            "--hub",
            &fixture.base_url,
            "--token",
            &fixture.analytics_token,
            "--range",
            "7d",
            "--json",
        ],
    )?;
    assert_eq!(cli_machines["machines"], dash_machines["machines"]);
    assert_eq!(cli_machines["total"], json!(2));

    let dash_progress = dashboard_get(&fixture, "/api/v1/progress").await?;
    let cli_progress = run_bin_json(
        cli_home.path(),
        &[
            "query",
            "progress",
            "--hub",
            &fixture.base_url,
            "--token",
            &fixture.analytics_token,
            "--json",
        ],
    )?;
    assert_eq!(cli_progress, dash_progress);
    let dash = dashboard_get(&fixture, "/api/v1/plan-usage").await?;
    let cli = run_bin_json(
        cli_home.path(),
        &[
            "query",
            "subscriptions",
            "--hub",
            &fixture.base_url,
            "--token",
            &fixture.analytics_token,
            "--json",
        ],
    )?;
    assert_eq!(cli["cycles"][0]["used_bps"], 4125);
    for key in ["cycles", "claude_setup", "claude_seen", "claude_supplied"] {
        assert_eq!(cli[key], dash[key]);
    }

    let dash_integrations = dashboard_get(&fixture, "/api/v1/integrations").await?;
    let cli_integrations = run_bin_json(
        cli_home.path(),
        &[
            "query",
            "integrations",
            "--hub",
            &fixture.base_url,
            "--token",
            &fixture.analytics_token,
            "--json",
        ],
    )?;
    assert_eq!(
        cli_integrations["integrations"],
        dash_integrations["integrations"]
    );
    assert_eq!(
        cli_integrations["local_machine_id"],
        dash_integrations["local_machine_id"]
    );

    // 8. Access levels: analytics token does metadata-only search and is forbidden from traces.
    let meta_only_empty = run_bin_json(
        cli_home.path(),
        &[
            "query",
            "sessions",
            "--hub",
            &fixture.base_url,
            "--token",
            &fixture.analytics_token,
            "--range",
            "7d",
            "--search",
            "authentication-spike-sentinel",
            "--json",
        ],
    )?;
    assert_eq!(meta_only_empty["total"], json!(0));
    assert_eq!(meta_only_empty["sessions"], json!([]));

    let denied_trace_search = run_bin(
        cli_home.path(),
        &[
            "query",
            "traces",
            "--hub",
            &fixture.base_url,
            "--token",
            &fixture.analytics_token,
            "--search",
            "authentication-spike-sentinel",
            "--json",
        ],
    )?;
    assert!(!denied_trace_search.status.success());
    assert!(denied_trace_search.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&denied_trace_search.stderr)
            .to_lowercase()
            .contains("forbidden")
    );

    let denied_trace_fetch = run_bin(
        cli_home.path(),
        &[
            "query",
            "traces",
            &fixture.local_machine_id,
            "sess-local-1",
            "--hub",
            &fixture.base_url,
            "--token",
            &fixture.analytics_token,
            "--json",
        ],
    )?;
    assert!(!denied_trace_fetch.status.success());
    assert!(denied_trace_fetch.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&denied_trace_fetch.stderr)
            .to_lowercase()
            .contains("forbidden")
    );

    // 9. Traces-scoped token succeeds on transcript search and session transcript retrieval.
    let trace_search = run_bin_json(
        cli_home.path(),
        &[
            "query",
            "traces",
            "--hub",
            &fixture.base_url,
            "--token",
            &fixture.traces_token,
            "--range",
            "7d",
            "--search",
            "authentication-spike-sentinel",
            "--json",
        ],
    )?;
    assert_eq!(trace_search["total"], json!(1));
    assert_eq!(
        trace_search["sessions"][0]["session_id"],
        json!("sess-local-1")
    );
    assert_eq!(
        trace_search["sessions"][0]["matches"][0]["turn_index"],
        json!(0)
    );

    let dash_trace = dashboard_get(
        &fixture,
        &format!(
            "/api/v1/traces/sessions/{}/sess-local-1",
            fixture.local_machine_id
        ),
    )
    .await?;
    let cli_trace = run_bin_json(
        cli_home.path(),
        &[
            "query",
            "traces",
            &fixture.local_machine_id,
            "sess-local-1",
            "--hub",
            &fixture.base_url,
            "--token",
            &fixture.traces_token,
            "--json",
        ],
    )?;
    assert_eq!(cli_trace["turns"], dash_trace["turns"]);
    assert_eq!(cli_trace["turn_count"], dash_trace["turn_count"]);

    // 10. Stored credentials bind strictly to their intended Hub origin.
    let auth_set = run_bin_json(
        cli_home.path(),
        &[
            "query",
            "auth",
            "set",
            &fixture.base_url,
            "--token",
            &fixture.analytics_token,
            "--json",
        ],
    )?;
    assert_eq!(auth_set["configured"], json!(true));

    // Works without --hub / --token when using stored credentials.
    let using_stored = run_bin_json(cli_home.path(), &["query", "machines", "--json"])?;
    assert_eq!(using_stored["total"], json!(2));

    // Refuses to send stored credentials to a different Hub URL.
    let mismatch = run_bin(
        cli_home.path(),
        &["query", "machines", "--hub", "http://127.0.0.1:1", "--json"],
    )?;
    assert!(!mismatch.status.success());
    assert!(mismatch.stdout.is_empty());
    let mismatch_err = String::from_utf8_lossy(&mismatch.stderr);
    assert!(mismatch_err.contains("refusing to send them"));
    assert!(!mismatch_err.contains(&fixture.analytics_token));

    // 11. Distinct errors: empty results (exit 0) vs invalid args, not found, unreachable, revoked token.
    let empty_res = run_bin_json(
        cli_home.path(),
        &[
            "query",
            "sessions",
            "--machine",
            &fixture.remote_machine_id,
            "--model",
            "nonexistent-model-xyz",
            "--json",
        ],
    )?;
    assert_eq!(empty_res["total"], json!(0));

    let bad_arg = run_bin(
        cli_home.path(),
        &["query", "usage", "--by", "bogus", "--json"],
    )?;
    assert!(!bad_arg.status.success());
    assert!(bad_arg.stdout.is_empty());

    let missing_session = run_bin(
        cli_home.path(),
        &[
            "query",
            "session",
            &fixture.local_machine_id,
            "does-not-exist",
            "--json",
        ],
    )?;
    assert!(!missing_session.status.success());
    assert!(missing_session.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&missing_session.stderr)
            .to_lowercase()
            .contains("not found")
    );

    let unreachable = run_bin(
        cli_home.path(),
        &[
            "query",
            "overview",
            "--hub",
            "http://127.0.0.1:1",
            "--token",
            &fixture.analytics_token,
            "--json",
        ],
    )?;
    assert!(!unreachable.status.success());
    assert!(unreachable.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&unreachable.stderr)
            .to_lowercase()
            .contains("unreachable")
    );

    // Revoking the analytics token via hub state causes immediate Unauthorized failure.
    assert!(
        fixture
            .state
            .revoke_query_token(&fixture.analytics_token_id)?
    );
    let revoked = run_bin(cli_home.path(), &["query", "overview", "--json"])?;
    assert!(!revoked.status.success());
    assert!(revoked.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&revoked.stderr)
            .to_lowercase()
            .contains("unauthorized")
    );

    Ok(())
}

// Covers: R-QRY-1
#[test]
fn hub_query_token_cli_creates_lists_and_revokes_tokens() -> TestResult {
    let dir = TempDir::new()?;
    let db = dir.path().join("tokonomi.sqlite");
    let db_str = db.to_str().ok_or("utf8 db")?;

    let created = run_bin(
        dir.path(),
        &[
            "hub",
            "query-token",
            "create",
            "--label",
            "codex-readonly",
            "--db",
            db_str,
        ],
    )?;
    assert!(
        created.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&created.stderr)
    );
    let stdout = String::from_utf8(created.stdout)?;
    assert!(stdout.contains("Scope: analytics\n"));
    let token_id = stdout
        .lines()
        .find_map(|line| line.strip_prefix("Query token ID: "))
        .ok_or("missing token id")?
        .to_owned();
    let token_val = stdout
        .lines()
        .find_map(|line| line.strip_prefix("Query token: "))
        .ok_or("missing token value")?
        .to_owned();
    assert!(token_val.starts_with("tkq_"));

    let created_traces = run_bin(
        dir.path(),
        &[
            "hub",
            "query-token",
            "create",
            "--label",
            "debugger",
            "--traces",
            "--db",
            db_str,
        ],
    )?;
    assert!(created_traces.status.success());
    assert!(String::from_utf8(created_traces.stdout)?.contains("Scope: analytics+traces\n"));

    let listed = run_bin(dir.path(), &["hub", "query-token", "list", "--db", db_str])?;
    assert!(listed.status.success());
    let list_text = String::from_utf8(listed.stdout)?;
    assert!(list_text.contains(&format!("{token_id}\tcodex-readonly\tanalytics\tactive\n")));
    assert!(!list_text.contains(&token_val));

    let revoked = run_bin(
        dir.path(),
        &["hub", "query-token", "revoke", &token_id, "--db", db_str],
    )?;
    assert!(revoked.status.success());

    let listed_after = run_bin(dir.path(), &["hub", "query-token", "list", "--db", db_str])?;
    assert!(
        String::from_utf8(listed_after.stdout)?
            .contains(&format!("{token_id}\tcodex-readonly\tanalytics\trevoked\n"))
    );

    let unknown = run_bin(
        dir.path(),
        &[
            "hub",
            "query-token",
            "revoke",
            "q_nonexistent",
            "--db",
            db_str,
        ],
    )?;
    assert!(!unknown.status.success());
    Ok(())
}

// Covers: R-QRY-6
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn calendar_bounds_resolve_in_hub_configured_reporting_time_zone() -> TestResult {
    let dir = TempDir::new()?;
    let cli_home = TempDir::new()?;
    let config_path = dir.path().join("config.json");
    let db_path = dir.path().join("tokonomi.sqlite");
    std::fs::write(
        &config_path,
        json!({
            "db_path": db_path.display().to_string(),
            "reporting_time_zone": "America/New_York"
        })
        .to_string(),
    )?;

    // 2026-12-01 in America/New_York (EST, UTC-5) is [2026-12-01T05:00:00Z, 2026-12-02T05:00:00Z).
    let expected_since: Timestamp = "2026-12-01T05:00:00Z".parse()?;
    let expected_until: Timestamp = "2026-12-02T05:00:00Z".parse()?;
    let prev_evening_ny: Timestamp = "2026-12-01T02:00:00Z".parse()?;
    let target_evening_ny: Timestamp = "2026-12-02T02:00:00Z".parse()?;

    let state = HubState::open(
        &db_path,
        Arc::new(FixedClock(expected_until.as_microsecond())),
        Arc::new(Mutex::new(Vec::<u8>::new())),
    )?
    .with_config(&config_path)?;
    let local_id = state.local_machine_id().to_owned();
    state.store().ingest_events(
        &local_id,
        &[
            make_event(EventSpec {
                event_id: "ev-prev-ny-evening",
                tool: Tool::Codex,
                model: "gpt-5.2-codex",
                provider: Some("openai"),
                session_id: "sess-prev",
                parent_session_id: None,
                project: Some("github.com/org/tz"),
                ts_us: prev_evening_ny.as_microsecond(),
                input_tokens: 1_000,
                output_tokens: 100,
                actual_spend_nanodollars: None,
            })?,
            make_event(EventSpec {
                event_id: "ev-dec1-ny-evening",
                tool: Tool::Codex,
                model: "gpt-5.2-codex",
                provider: Some("openai"),
                session_id: "sess-dec1",
                parent_session_id: None,
                project: Some("github.com/org/tz"),
                ts_us: target_evening_ny.as_microsecond(),
                input_tokens: 2_500,
                output_tokens: 250,
                actual_spend_nanodollars: None,
            })?,
        ],
    )?;
    let token = state.create_query_token(Some("tz-reader"), false)?.token;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base_url = format!("http://{}", listener.local_addr()?);
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let serve_app = router(state.clone());
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, serve_app)
            .with_graceful_shutdown(async {
                let _ = rx.await;
            })
            .await;
    });

    // Without --time-zone: resolves 2026-12-01 in Hub's configured America/New_York.
    let without_tz = run_bin_json(
        cli_home.path(),
        &[
            "query",
            "overview",
            "--hub",
            &base_url,
            "--token",
            &token,
            "--since",
            "2026-12-01",
            "--until",
            "2026-12-01",
            "--json",
        ],
    )?;
    assert_eq!(without_tz["time_zone"], json!("America/New_York"));
    assert_eq!(
        without_tz["since_us"],
        json!(expected_since.as_microsecond())
    );
    assert_eq!(
        without_tz["until_us"],
        json!(expected_until.as_microsecond())
    );
    assert_eq!(without_tz["session_count"], json!(1));
    assert_eq!(without_tz["total_tokens"]["input_tokens"], json!(2_500));

    // With a conflicting --time-zone: Hub's configured reporting_time_zone takes precedence.
    let with_other_tz = run_bin_json(
        cli_home.path(),
        &[
            "query",
            "overview",
            "--hub",
            &base_url,
            "--token",
            &token,
            "--time-zone",
            "Asia/Tokyo",
            "--since",
            "2026-12-01",
            "--until",
            "2026-12-01",
            "--json",
        ],
    )?;
    assert_eq!(with_other_tz, without_tz);

    let _ = tx.send(());
    server.abort();
    Ok(())
}
