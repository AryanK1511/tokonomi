use std::collections::BTreeMap;
use std::error::Error;
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use http_body_util::BodyExt;
use jiff::Timestamp;
use proptest::prelude::*;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokonomi_core::model::{Tool, compute_event_id};
use tokonomi_core::pricing::{ModelRates, PriceCatalog, RateCard, TierMode};
use tokonomi_core::trace::{compute_source_hash, encode_chunk};
use tokonomi_hub::{AuditWriter, Clock, HubState, router, serve_with_shutdown};
use tokonomi_store::hub::MachineRecord;
use tower::ServiceExt;

type TestResult = Result<(), Box<dyn Error>>;

const T0: i64 = 1_800_000_000_000_000;
const DAY_US: i64 = 86_400_000_000;
const MIN_US: i64 = 60_000_000;

#[derive(Debug)]
struct ManualClock(AtomicI64);

impl Clock for ManualClock {
    fn now_us(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

struct ApiHarness {
    dir: TempDir,
    clock: Arc<ManualClock>,
    state: HubState,
}

impl ApiHarness {
    fn new(config_patch: Option<Value>) -> Result<Self, Box<dyn Error>> {
        let dir = TempDir::new()?;
        let clock = Arc::new(ManualClock(AtomicI64::new(T0)));
        let audit: AuditWriter = Arc::new(Mutex::new(Vec::new()));
        let config_path = dir.path().join("config.json");
        let mut cfg: Value =
            serde_json::from_str(&tokonomi_core::config::default_tokonomi_config_json())?;
        for (k, v) in config_patch
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default()
        {
            if matches!(
                k.as_str(),
                "subscriptions" | "usage_mappings" | "reporting_time_zone"
            ) {
                cfg[k] = v;
            } else {
                cfg["hub"][k] = v;
            }
        }
        std::fs::write(&config_path, serde_json::to_string_pretty(&cfg)?)?;
        let state = HubState::open(&dir.path().join("tokonomi.sqlite"), clock.clone(), audit)?
            .with_config(&config_path)?;
        Ok(Self { dir, clock, state })
    }

    fn remote_records(&self) -> Result<Vec<MachineRecord>, Box<dyn Error>> {
        let local = self.state.local_machine_id();
        Ok(self
            .state
            .store()
            .list_machine_records()?
            .into_iter()
            .filter(|r| r.machine_id != local)
            .collect())
    }

    fn advance(&self, us: i64) {
        self.clock.0.fetch_add(us, Ordering::SeqCst);
    }

    async fn req(
        &self,
        method: &str,
        uri: &str,
        headers: &[(&str, String)],
        body: Option<Vec<u8>>,
    ) -> Result<(StatusCode, HeaderMap, Vec<u8>), Box<dyn Error>> {
        let mut builder = Request::builder().method(method).uri(uri);
        for (k, v) in headers {
            builder = builder.header(*k, v);
        }
        let request = builder.body(Body::from(body.unwrap_or_default()))?;
        let Ok(response) = router(self.state.clone()).oneshot(request).await;
        let status = response.status();
        let resp_headers = response.headers().clone();
        let bytes = response.into_body().collect().await?.to_bytes().to_vec();
        Ok((status, resp_headers, bytes))
    }

    async fn json_req(
        &self,
        method: &str,
        uri: &str,
        headers: &[(&str, String)],
        body: Option<Value>,
    ) -> Result<(StatusCode, HeaderMap, Value), Box<dyn Error>> {
        let mut hdrs = headers.to_vec();
        let bytes = body.map(|v| {
            hdrs.push(("content-type", "application/json".to_owned()));
            v.to_string().into_bytes()
        });
        let (status, resp_headers, raw) = self.req(method, uri, &hdrs, bytes).await?;
        let val = if raw.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&raw)
                .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).into_owned()))
        };
        Ok((status, resp_headers, val))
    }

    async fn enroll_with_meta(
        &self,
        hostname: &str,
        os: Option<&str>,
        arch: Option<&str>,
        agent_version: Option<&str>,
    ) -> Result<(String, String), Box<dyn Error>> {
        let (status, _, tok) = self
            .json_req("POST", "/api/v1/join-tokens", &[], Some(json!({})))
            .await?;
        assert_eq!(status, StatusCode::CREATED);
        let join_token = tok["join_token"].as_str().ok_or("join_token")?.to_owned();
        let mut payload = json!({
            "join_token": join_token,
            "hostname": hostname,
        });
        if let Some(v) = os {
            payload["os"] = json!(v);
        }
        if let Some(v) = arch {
            payload["arch"] = json!(v);
        }
        if let Some(v) = agent_version {
            payload["agent_version"] = json!(v);
        }
        let (status, _, enrolled) = self
            .json_req("POST", "/api/v1/agent/enroll", &[], Some(payload))
            .await?;
        assert_eq!(status, StatusCode::CREATED, "{enrolled}");
        Ok((
            enrolled["machine_id"]
                .as_str()
                .ok_or("machine_id")?
                .to_owned(),
            enrolled["machine_secret"]
                .as_str()
                .ok_or("machine_secret")?
                .to_owned(),
        ))
    }

    async fn ingest(
        &self,
        secret: &str,
        events: Value,
    ) -> Result<(StatusCode, Value), Box<dyn Error>> {
        let (status, _, body) = self
            .json_req(
                "POST",
                "/api/v1/agent/ingest",
                &[("authorization", format!("Bearer {secret}"))],
                Some(json!({ "events": events })),
            )
            .await?;
        Ok((status, body))
    }

    async fn upload_trace(
        &self,
        secret: &str,
        tool: Tool,
        session_id: &str,
        seq: u64,
        raw: &[u8],
    ) -> Result<StatusCode, Box<dyn Error>> {
        let encoded = encode_chunk(raw)?;
        let source_hash = compute_source_hash(tool, &format!("{session_id}.jsonl"), None, 1);
        let (status, _, _) = self
            .req(
                "POST",
                "/api/v1/agent/traces/chunks",
                &[
                    ("authorization", format!("Bearer {secret}")),
                    ("content-type", "application/zstd".to_owned()),
                    ("x-tokonomi-tool", tool.as_str().to_owned()),
                    ("x-tokonomi-session-id", session_id.to_owned()),
                    ("x-tokonomi-source-hash", source_hash),
                    ("x-tokonomi-seq", seq.to_string()),
                    ("x-tokonomi-sha256", encoded.sha256),
                ],
                Some(encoded.compressed),
            )
            .await?;
        Ok(status)
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "concise JSON event builder for integration tests"
)]
fn event_json(
    tool: Tool,
    session_id: &str,
    native_key: &str,
    model: &str,
    ts_us: i64,
    input_tokens: u64,
    output_tokens: u64,
    project: Option<&str>,
    parent_session_id: Option<&str>,
    is_subagent: bool,
) -> Result<Value, Box<dyn Error>> {
    let ts = Timestamp::from_microsecond(ts_us)?.to_string();
    Ok(json!({
        "event_id": compute_event_id(tool, session_id, native_key),
        "tool": tool.as_str(),
        "model": model,
        "session_id": session_id,
        "is_subagent": is_subagent,
        "subagent_id": is_subagent.then(|| format!("sub-{session_id}")),
        "timestamp": ts,
        "tokens": {
            "input_tokens": input_tokens,
            "output_tokens": output_tokens,
            "thinking_tokens": 0,
            "cache_read_tokens": 0,
            "cache_write_5m_tokens": 0,
            "cache_write_1h_tokens": 0
        },
        "project": project,
        "parent_session_id": parent_session_id
    }))
}

fn fixed_catalog(
    model: &str,
    input_micro_per_mtok: u64,
    output_micro_per_mtok: u64,
) -> PriceCatalog {
    let mut models = BTreeMap::new();
    models.insert(
        model.to_owned(),
        RateCard {
            base: ModelRates {
                input_micro_per_mtok,
                output_micro_per_mtok,
                thinking_micro_per_mtok: output_micro_per_mtok,
                cache_read_micro_per_mtok: input_micro_per_mtok / 10,
                cache_write_5m_micro_per_mtok: input_micro_per_mtok,
                cache_write_1h_micro_per_mtok: input_micro_per_mtok,
            },
            above_200k: None,
            tier_mode: TierMode::WholeRequest,
        },
    );
    PriceCatalog {
        generated_at: Timestamp::UNIX_EPOCH,
        models,
    }
}

fn collect_prod_rs(dir: &Path, out: &mut String) -> Result<(), Box<dyn Error>> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            collect_prod_rs(&path, out)?;
        } else if path.extension().is_some_and(|e| e == "rs") {
            let content = std::fs::read_to_string(path)?;
            let prod = content.split("#[cfg(test)]").next().unwrap_or(&content);
            out.push_str(prod);
            out.push('\n');
        }
    }
    Ok(())
}

// Covers: R-API-9
#[tokio::test]
async fn agent_endpoints_record_last_seen_and_telemetry_without_clearing() -> TestResult {
    let hub = ApiHarness::new(None)?;
    let (machine_id, secret) = hub
        .enroll_with_meta("mbp-dev", Some("macOS 15.4"), Some("arm64"), Some("0.4.0"))
        .await?;

    let records = hub.remote_records()?;
    assert_eq!(records[0].os.as_deref(), Some("macOS 15.4"));
    assert_eq!(records[0].arch.as_deref(), Some("arm64"));
    assert_eq!(records[0].agent_version.as_deref(), Some("0.4.0"));
    assert_eq!(records[0].last_seen_at_us, Some(T0));

    hub.advance(60 * MIN_US);
    let (status, _, _) = hub
        .json_req(
            "POST",
            "/api/v1/agent/heartbeat",
            &[("authorization", format!("Bearer {secret}"))],
            Some(json!({ "agent_version": "0.4.1" })),
        )
        .await?;
    assert_eq!(status, StatusCode::OK);

    let records = hub.remote_records()?;
    assert_eq!(records[0].os.as_deref(), Some("macOS 15.4"));
    assert_eq!(records[0].arch.as_deref(), Some("arm64"));
    assert_eq!(records[0].agent_version.as_deref(), Some("0.4.1"));
    assert_eq!(records[0].last_seen_at_us, Some(T0 + 60 * MIN_US));

    // Empty body heartbeat is also accepted and updates last_seen_at_us
    hub.advance(MIN_US);
    let (status, _, _) = hub
        .req(
            "POST",
            "/api/v1/agent/heartbeat",
            &[("authorization", format!("Bearer {secret}"))],
            None,
        )
        .await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        hub.remote_records()?[0].last_seen_at_us,
        Some(T0 + 61 * MIN_US)
    );

    hub.advance(MIN_US);
    let (status, _) = hub.ingest(&secret, json!([])).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        hub.remote_records()?[0].last_seen_at_us,
        Some(T0 + 62 * MIN_US)
    );

    hub.advance(MIN_US);
    let status = hub
        .upload_trace(
            &secret,
            Tool::ClaudeCode,
            "s-meta",
            0,
            b"{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n",
        )
        .await?;
    assert_eq!(status, StatusCode::OK);
    let rec = hub
        .state
        .store()
        .list_machine_records()?
        .into_iter()
        .find(|r| r.machine_id == machine_id)
        .ok_or("missing machine")?;
    assert_eq!(rec.last_seen_at_us, Some(T0 + 63 * MIN_US));
    Ok(())
}

// Covers: R-API-10
#[tokio::test]
async fn ingest_enforces_exclude_projects_exact_prefix_and_glob_case_insensitively() -> TestResult {
    let hub = ApiHarness::new(Some(json!({
        "logging": {
            "traces": true,
            "tools": ["claude_code", "codex", "antigravity"],
            "exclude_projects": ["/Users/Dev/Private", "github.com/secret-org/*"],
            "exclude_trace_projects": []
        }
    })))?;
    let (machine_id, secret) = hub.enroll_with_meta("mbp", None, None, None).await?;

    let events = json!([
        event_json(
            Tool::ClaudeCode,
            "s1",
            "exact",
            "claude-sonnet-4-5",
            T0,
            100,
            10,
            Some("/users/dev/private"),
            None,
            false
        )?,
        event_json(
            Tool::ClaudeCode,
            "s1",
            "prefix",
            "claude-sonnet-4-5",
            T0 + 1,
            100,
            10,
            Some("/Users/Dev/Private/taxes"),
            None,
            false
        )?,
        event_json(
            Tool::ClaudeCode,
            "s1",
            "glob",
            "claude-sonnet-4-5",
            T0 + 2,
            100,
            10,
            Some("GitHub.com/Secret-Org/repo"),
            None,
            false
        )?,
        event_json(
            Tool::ClaudeCode,
            "s1",
            "sibling",
            "claude-sonnet-4-5",
            T0 + 3,
            100,
            10,
            Some("/Users/Dev/Private2"),
            None,
            false
        )?,
        event_json(
            Tool::ClaudeCode,
            "s1",
            "empty",
            "claude-sonnet-4-5",
            T0 + 4,
            100,
            10,
            Some(""),
            None,
            false
        )?,
        event_json(
            Tool::ClaudeCode,
            "s1",
            "none",
            "claude-sonnet-4-5",
            T0 + 5,
            100,
            10,
            None,
            None,
            false
        )?,
    ]);
    let (status, body) = hub.ingest(&secret, events).await?;
    assert_eq!(status, StatusCode::OK);
    assert!(body["collection_policy"].is_object());

    let stored = hub.state.store().list_usage_events(&machine_id)?;
    assert_eq!(stored.len(), 3, "{stored:?}");
    let kept_projects: Vec<Option<String>> = stored.into_iter().map(|e| e.project).collect();
    assert_eq!(
        kept_projects,
        vec![
            Some("/Users/Dev/Private2".to_owned()),
            Some(String::new()),
            None
        ]
    );
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(12))]
    // Covers: R-API-10
    #[test]
    fn exclude_projects_never_matches_sibling_prefix_without_slash(
        base in "[a-z]{3,10}",
        suffix in "[a-z0-9]{1,6}",
    ) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        let hub = ApiHarness::new(Some(json!({
            "logging": {
                "traces": true,
                "tools": ["claude_code", "codex", "antigravity"],
                "exclude_projects": [format!("/work/{base}")],
                "exclude_trace_projects": []
            }
        })))
        .map_err(|e| TestCaseError::fail(e.to_string()))?;
        let (machine_id, secret) = rt
            .block_on(hub.enroll_with_meta("host", None, None, None))
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        let excluded_child = format!("/work/{base}/{suffix}");
        let allowed_sibling = format!("/work/{base}{suffix}");
        let evs = json!([
            event_json(Tool::ClaudeCode, "s", "k1", "gpt-5", T0, 10, 5, Some(&excluded_child), None, false)
                .map_err(|e| TestCaseError::fail(e.to_string()))?,
            event_json(Tool::ClaudeCode, "s", "k2", "gpt-5", T0 + 1, 10, 5, Some(&allowed_sibling), None, false)
                .map_err(|e| TestCaseError::fail(e.to_string()))?,
        ]);
        let (status, _) = rt
            .block_on(hub.ingest(&secret, evs))
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        prop_assert_eq!(status, StatusCode::OK);
        let stored = hub
            .state
            .store()
            .list_usage_events(&machine_id)
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        prop_assert_eq!(stored.len(), 1);
        prop_assert_eq!(stored[0].project.as_deref(), Some(allowed_sibling.as_str()));
    }
}

// Covers: R-API-11
#[tokio::test]
async fn hub_starts_unpriced_supports_runtime_replacement_and_zero_floats() -> TestResult {
    let mut prod_src = String::new();
    collect_prod_rs(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut prod_src,
    )?;
    assert!(
        !prod_src.contains("f32") && !prod_src.contains("f64"),
        "tokonomi-hub production source must not use floating point types"
    );

    let hub = ApiHarness::new(None)?;
    assert!(hub.state.price_catalog().models.is_empty());

    let (_, secret) = hub
        .enroll_with_meta("pricing-host", None, None, None)
        .await?;
    let ev = event_json(
        Tool::ClaudeCode,
        "s-price",
        "k1",
        "custom-exact-model",
        T0,
        1_000_000,
        500_000,
        Some("/w/p"),
        None,
        false,
    )?;
    hub.ingest(&secret, json!([ev])).await?;

    let (status, _, before) = hub
        .json_req("GET", "/api/v1/overview?range=all", &[], None)
        .await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(before["cost_nanodollars"].as_u64(), Some(0));
    assert_eq!(before["unpriced_events"].as_u64(), Some(1));

    // Runtime catalog swap reprices immediately without restarting
    // 1M input * 10 USD/Mtok ($10) + 0.5M output * 20 USD/Mtok ($10) = $20 = 20_000_000_000 nanodollars
    hub.state
        .set_price_catalog(fixed_catalog("custom-exact-model", 10_000_000, 20_000_000));
    let (status, _, after) = hub
        .json_req("GET", "/api/v1/overview?range=all", &[], None)
        .await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(after["cost_nanodollars"].as_u64(), Some(20_000_000_000));
    assert_eq!(after["unpriced_events"].as_u64(), Some(0));
    Ok(())
}

// Covers: R-API-12
#[tokio::test]
async fn overview_computes_exact_costs_burn_series_and_rejects_bad_range() -> TestResult {
    let hub = ApiHarness::new(None)?;
    hub.state
        .set_price_catalog(fixed_catalog("test-model", 10_000_000, 20_000_000));
    let (_, secret) = hub
        .enroll_with_meta("m1", Some("Linux"), Some("x86_64"), Some("0.5.0"))
        .await?;

    // 1 event within 24h ($20), 1 event 10 days ago ($10), 1 unpriced event within 24h
    let ev_recent = event_json(
        Tool::ClaudeCode,
        "s1",
        "k1",
        "test-model",
        T0 - MIN_US,
        1_000_000,
        500_000,
        Some("/w/a"),
        None,
        false,
    )?;
    let ev_old = event_json(
        Tool::Codex,
        "s2",
        "k2",
        "test-model",
        T0 - 10 * DAY_US,
        1_000_000,
        0,
        Some("/w/b"),
        None,
        true,
    )?;
    let ev_unpriced = event_json(
        Tool::Antigravity,
        "s3",
        "k3",
        "mystery-model",
        T0 - 2 * MIN_US,
        100,
        50,
        None,
        None,
        false,
    )?;
    hub.ingest(&secret, json!([ev_recent, ev_old, ev_unpriced]))
        .await?;

    let (status, _, ov_24h) = hub
        .json_req("GET", "/api/v1/overview?range=24h", &[], None)
        .await?;
    assert_eq!(status, StatusCode::OK, "{ov_24h}");
    assert_eq!(ov_24h["range"], json!("24h"));
    assert_eq!(ov_24h["cost_nanodollars"].as_u64(), Some(20_000_000_000));
    assert_eq!(ov_24h["unpriced_models"], json!(["mystery-model"]));
    assert_eq!(ov_24h["unpriced_events"].as_u64(), Some(1));
    assert_eq!(ov_24h["active_machine_count"].as_u64(), Some(1));
    assert_eq!(ov_24h["total_machine_count"].as_u64(), Some(2));
    let tools = ov_24h["by_tool"].as_array().ok_or("by_tool")?;
    for tool in ["claude_code", "antigravity"] {
        assert!(tools.iter().any(|row| row["tool"] == tool));
    }
    assert!(
        ov_24h["burn_series"]
            .as_array()
            .is_some_and(|series| !series.is_empty())
    );

    let (status, _, ov_30d) = hub.json_req("GET", "/api/v1/overview", &[], None).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ov_30d["cost_nanodollars"].as_u64(), Some(30_000_000_000));

    let (bad_status, _, _) = hub
        .json_req("GET", "/api/v1/overview?range=12y", &[], None)
        .await?;
    assert_eq!(bad_status, StatusCode::BAD_REQUEST);
    Ok(())
}

// Covers: R-API-13
#[tokio::test]
async fn attribution_groups_across_all_dimensions_and_validates_params() -> TestResult {
    let hub = ApiHarness::new(None)?;
    hub.state
        .set_price_catalog(fixed_catalog("test-model", 10_000_000, 0));
    let (m1, s1) = hub.enroll_with_meta("host-a", None, None, None).await?;
    let (m2, s2) = hub.enroll_with_meta("host-b", None, None, None).await?;

    let e1 = event_json(
        Tool::ClaudeCode,
        "s1",
        "k1",
        "test-model",
        T0 - MIN_US,
        1_000_000,
        0,
        Some("/work/alpha"),
        None,
        false,
    )?;
    let e2 = event_json(
        Tool::Codex,
        "s2",
        "k2",
        "test-model",
        T0 - DAY_US,
        3_000_000,
        0,
        Some("/work/beta"),
        Some("s1"),
        true,
    )?;
    hub.ingest(&s1, json!([e1])).await?;
    hub.ingest(&s2, json!([e2])).await?;

    for dim in ["machine", "project", "tool", "model", "subagent", "day"] {
        let (status, _, body) = hub
            .json_req(
                "GET",
                &format!("/api/v1/attribution?by={dim}&range=30d"),
                &[],
                None,
            )
            .await?;
        assert_eq!(status, StatusCode::OK, "dim={dim} body={body}");
        assert_eq!(body["group_by"], json!(dim));
        assert_eq!(
            body["total_cost_nanodollars"].as_u64(),
            Some(40_000_000_000),
            "dim={dim}"
        );
        let row_sum: u64 = body["rows"]
            .as_array()
            .ok_or("rows")?
            .iter()
            .filter_map(|r| r["cost_nanodollars"].as_u64())
            .sum();
        assert_eq!(row_sum, 40_000_000_000, "dim={dim}");
    }

    // Filter by machine_id
    let (status, _, by_m) = hub
        .json_req(
            "GET",
            &format!("/api/v1/attribution?by=project&machine_id={m1}"),
            &[],
            None,
        )
        .await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        by_m["total_cost_nanodollars"].as_u64(),
        Some(10_000_000_000)
    );
    assert_ne!(m1, m2);

    for bad in [
        "/api/v1/attribution?by=bogus",
        "/api/v1/attribution?range=bogus",
        "/api/v1/attribution?tool=cursor",
        "/api/v1/attribution?subagents=maybe",
    ] {
        let (status, _, _) = hub.json_req("GET", bad, &[], None).await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    }
    Ok(())
}

// Covers: R-API-14 R-DRILL-2 R-DRILL-4
#[tokio::test]
async fn sessions_list_and_detail_return_tree_steps_and_404_when_missing() -> TestResult {
    let hub = ApiHarness::new(None)?;
    hub.state
        .set_price_catalog(fixed_catalog("test-model", 10_000_000, 0));
    let (m1, s1) = hub
        .enroll_with_meta("workstation", None, None, None)
        .await?;

    let root = event_json(
        Tool::ClaudeCode,
        "sess-parent",
        "k1",
        "test-model",
        T0 - 10 * MIN_US,
        1_000_000,
        0,
        Some("/work/tokonomi"),
        None,
        false,
    )?;
    let child = event_json(
        Tool::ClaudeCode,
        "sess-sub",
        "k2",
        "test-model",
        T0 - 5 * MIN_US,
        500_000,
        0,
        Some("/work/tokonomi"),
        Some("sess-parent"),
        true,
    )?;
    hub.ingest(&s1, json!([root, child])).await?;
    hub.upload_trace(
        &s1,
        Tool::ClaudeCode,
        "sess-parent",
        0,
        b"{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hello\"}}\n",
    )
    .await?;

    let (status, _, list) = hub
        .json_req(
            "GET",
            "/api/v1/sessions?tool=claude_code&q=tokonomi",
            &[],
            None,
        )
        .await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["total"].as_u64(), Some(1));
    assert_eq!(list["sessions"].as_array().map(Vec::len), Some(1));
    let parent_summary = list["sessions"]
        .as_array()
        .ok_or("sessions")?
        .iter()
        .find(|s| s["session_id"] == "sess-parent")
        .ok_or("missing parent")?;
    assert_eq!(parent_summary["subagent_count"].as_u64(), Some(1));
    assert_eq!(parent_summary["has_traces"], json!(true));
    assert_eq!(
        parent_summary["cost_nanodollars"].as_u64(),
        Some(15_000_000_000)
    );

    let (status, _, detail) = hub
        .json_req(
            "GET",
            &format!("/api/v1/sessions/{m1}/sess-parent"),
            &[],
            None,
        )
        .await?;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(detail["session"]["session_id"], json!("sess-parent"));
    assert_eq!(detail["tree"]["cost_nanodollars"], 10_000_000_000_u64);
    assert_eq!(
        detail["tree"]["children"][0]["cost_nanodollars"],
        5_000_000_000_u64
    );
    assert_eq!(detail["tree"]["children"].as_array().map(Vec::len), Some(1));
    assert_eq!(detail["steps"].as_array().map(Vec::len), Some(2));

    let (missing, _, _) = hub
        .json_req("GET", &format!("/api/v1/sessions/{m1}/nope"), &[], None)
        .await?;
    assert_eq!(missing, StatusCode::NOT_FOUND);
    Ok(())
}

// Covers: R-API-15, R-API-16
#[tokio::test]
async fn trace_search_transcript_and_delete_preserve_usage_and_reject_invalid_delete() -> TestResult
{
    let hub = ApiHarness::new(None)?;
    let (m1, s1) = hub.enroll_with_meta("box-1", None, None, None).await?;
    let ev = event_json(
        Tool::ClaudeCode,
        "sess-tr",
        "k1",
        "claude-sonnet-4-5",
        T0 - 5 * DAY_US,
        1_000,
        200,
        Some("/w/traceproj"),
        None,
        false,
    )?;
    hub.ingest(&s1, json!([ev])).await?;
    let trace_raw = concat!(
        "{\"type\":\"user\",\"timestamp\":\"2026-12-05T10:00:00Z\",\"message\":{\"role\":\"user\",\"content\":\"Find quantum widgets\"}}\n",
        "{\"type\":\"assistant\",\"timestamp\":\"2026-12-05T10:00:05Z\",\"message\":{\"model\":\"claude-sonnet-4-5\",\"content\":[{\"type\":\"text\",\"text\":\"Located quantum widgets in src/lib.rs\"}]}}\n"
    );
    assert_eq!(
        hub.upload_trace(&s1, Tool::ClaudeCode, "sess-tr", 0, trace_raw.as_bytes())
            .await?,
        StatusCode::OK
    );
    hub.state.reindex_traces()?;

    let (status, _, search) = hub
        .json_req(
            "GET",
            "/api/v1/traces/search?q=quantum&tool=claude_code&project=/w/traceproj",
            &[],
            None,
        )
        .await?;
    assert_eq!(status, StatusCode::OK, "{search}");
    assert_eq!(search["total_hits"].as_u64(), Some(2));
    assert_eq!(search["hits"][0]["machine_hostname"], json!("box-1"));

    let (status, _, transcript) = hub
        .json_req(
            "GET",
            &format!("/api/v1/traces/sessions/{m1}/sess-tr"),
            &[],
            None,
        )
        .await?;
    assert_eq!(status, StatusCode::OK, "{transcript}");
    assert_eq!(transcript["turn_count"].as_u64(), Some(2));
    assert_eq!(transcript["turns"][0]["role"], json!("user"));
    assert_eq!(transcript["turns"][1]["role"], json!("assistant"));

    let (missing, _, _) = hub
        .json_req(
            "GET",
            &format!("/api/v1/traces/sessions/{m1}/missing"),
            &[],
            None,
        )
        .await?;
    assert_eq!(missing, StatusCode::NOT_FOUND);

    // Invalid DELETE payloads -> 400 and delete nothing
    for bad in [
        json!({}),
        json!({ "session_id": "sess-tr" }),
        json!({ "machine_id": m1, "session_id": "  " }),
        json!({ "machine_id": m1, "session_id": null }),
        json!({ "machine_id": m1, "project": "" }),
        json!({ "machine_id": m1, "tool": "all" }),
        json!({ "machine_id": m1, "session_id":"sess-tr", "tool":" " }),
        json!({ "machine_id": m1, "session_id":"sess-tr", "tool":null }),
        json!({ "older_than_days": 0 }),
        json!({ "machine_id": m1, "project": "/w/traceproj" }),
    ] {
        let (status, _, _) = hub
            .json_req("DELETE", "/api/v1/traces", &[], Some(bad.clone()))
            .await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    }
    assert_eq!(hub.state.store().list_trace_chunks(None)?.len(), 1);

    // Valid DELETE by (machine_id, session_id) without tool -> deletes traces, keeps usage & sessions
    let (status, _, del) = hub
        .json_req(
            "DELETE",
            "/api/v1/traces",
            &[],
            Some(json!({ "machine_id": m1, "session_id": "sess-tr" })),
        )
        .await?;
    assert_eq!(status, StatusCode::OK, "{del}");
    assert_eq!(del["deleted_chunks"].as_u64(), Some(1));
    assert_eq!(del["deleted_sessions"].as_u64(), Some(1));
    assert_eq!(del["usage_events_preserved"], json!(true));
    assert!(hub.state.store().list_trace_chunks(None)?.is_empty());
    assert_eq!(hub.state.store().list_usage_events(&m1)?.len(), 1);
    assert_eq!(hub.state.store().list_sessions(Some(&m1))?.len(), 1);
    Ok(())
}

// Covers: R-API-17
#[tokio::test]
async fn machines_endpoint_reports_online_offline_revoked_and_rolling_metrics() -> TestResult {
    let hub = ApiHarness::new(None)?;
    hub.state
        .set_price_catalog(fixed_catalog("test-model", 10_000_000, 0));

    let (m_online, s_online) = hub
        .enroll_with_meta("online-box", Some("macOS"), Some("arm64"), Some("0.5.0"))
        .await?;
    let (m_offline, _s_offline) = hub
        .enroll_with_meta("offline-box", Some("Linux"), Some("x86_64"), Some("0.4.9"))
        .await?;
    let (m_revoked, _s_revoked) = hub
        .enroll_with_meta("revoked-box", Some("Linux"), Some("arm64"), Some("0.4.8"))
        .await?;

    hub.state.revoke_machine(&m_revoked)?;

    // Advance 11 minutes so m_offline is >10m stale; keep m_online fresh via ingest
    hub.advance(11 * MIN_US);
    let now = hub.clock.now_us();
    let ev = event_json(
        Tool::Codex,
        "s-m",
        "k1",
        "test-model",
        now - MIN_US,
        1_000_000,
        0,
        None,
        None,
        false,
    )?;
    hub.ingest(&s_online, json!([ev])).await?;

    let (status, _, body) = hub.json_req("GET", "/api/v1/machines", &[], None).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let list = body["machines"].as_array().ok_or("machines array")?;
    assert_eq!(list.len(), 4);
    assert!(
        list.iter()
            .any(|m| m["machine_id"] == hub.state.local_machine_id() && m["is_local"] == true)
    );

    let find = |id: &str| list.iter().find(|m| m["machine_id"] == id);
    let online = find(&m_online).ok_or("online")?;
    assert_eq!(online["status"], json!("online"));
    assert_eq!(online["event_count"].as_u64(), Some(1));
    assert_eq!(online["cost_nanodollars"].as_u64(), Some(10_000_000_000));
    assert_eq!(online["active_tools"], json!(["codex"]));
    assert_eq!(online["os"], json!("macOS"));

    let offline = find(&m_offline).ok_or("offline")?;
    assert_eq!(offline["status"], json!("offline"));

    let revoked = find(&m_revoked).ok_or("revoked")?;
    assert_eq!(revoked["status"], json!("revoked"));
    assert!(revoked["revoked_at"].is_string());
    Ok(())
}

// Covers: R-API-18
#[tokio::test]
async fn sse_stream_emits_heartbeat_usage_config_and_ping_events() -> TestResult {
    let hub = ApiHarness::new(None)?;
    let state = hub
        .state
        .clone()
        .with_sse_ping_interval(Duration::from_millis(80));
    let (m1, secret) = hub.enroll_with_meta("sse-host", None, None, None).await?;

    let req = Request::builder()
        .method("GET")
        .uri("/api/v1/stream")
        .body(Body::empty())?;
    let Ok(response) = router(state.clone()).oneshot(req).await;
    assert_eq!(response.status(), StatusCode::OK);
    let ct = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(ct.starts_with("text/event-stream"), "content-type={ct}");

    let mut body = response.into_body();

    state.set_price_catalog(fixed_catalog("test-model", 1_000_000, 2_000_000));

    // Trigger machine_heartbeat
    let hb_req = Request::builder()
        .method("POST")
        .uri("/api/v1/agent/heartbeat")
        .header("authorization", format!("Bearer {secret}"))
        .body(Body::from("{}"))?;
    let Ok(hb_resp) = router(state.clone()).oneshot(hb_req).await;
    assert_eq!(hb_resp.status(), StatusCode::OK);

    // Trigger usage_updated
    let ev = event_json(
        Tool::ClaudeCode,
        "s-sse",
        "k1",
        "gpt-5",
        T0,
        10,
        5,
        None,
        None,
        false,
    )?;
    let ing_req = Request::builder()
        .method("POST")
        .uri("/api/v1/agent/ingest")
        .header("authorization", format!("Bearer {secret}"))
        .header("content-type", "application/json")
        .body(Body::from(json!({ "events": [ev] }).to_string()))?;
    let Ok(ing_resp) = router(state.clone()).oneshot(ing_req).await;
    assert_eq!(ing_resp.status(), StatusCode::OK);

    // Trigger config_changed via PUT /api/v1/config
    let rev = state.active_revision().ok_or("revision")?;
    let mut next_cfg: Value = serde_json::from_str(&std::fs::read_to_string(
        hub.dir.path().join("config.json"),
    )?)?;
    next_cfg["hub"]["logging"]["traces"] = json!(false);
    let put_req = Request::builder()
        .method("PUT")
        .uri("/api/v1/config")
        .header("if-match", format!("\"{rev}\""))
        .header("content-type", "application/json")
        .body(Body::from(next_cfg.to_string()))?;
    let Ok(put_resp) = router(state.clone()).oneshot(put_req).await;
    assert_eq!(put_resp.status(), StatusCode::OK);

    let mut collected = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline {
        if collected.contains("machine_heartbeat")
            && collected.contains("usage_updated")
            && collected.contains(r#""event_count":0"#)
            && collected.contains("config_changed")
            && collected.contains("ping")
        {
            break;
        }
        match tokio::time::timeout(Duration::from_millis(300), body.frame()).await {
            Ok(Some(Ok(frame))) => {
                if let Some(data) = frame.data_ref() {
                    collected.push_str(&String::from_utf8_lossy(data));
                }
            }
            _ => break,
        }
    }
    assert!(collected.contains("machine_heartbeat"), "{collected}");
    assert!(collected.contains(&m1), "{collected}");
    assert!(collected.contains("usage_updated"), "{collected}");
    assert!(collected.contains(r#""event_count":0"#), "{collected}");
    assert!(collected.contains(r#""event_count":1"#), "{collected}");
    assert!(collected.contains("config_changed"), "{collected}");
    assert!(collected.contains("ping"), "{collected}");
    Ok(())
}

// Covers: R-API-19
#[tokio::test]
async fn spa_fallback_serves_assets_handles_304_and_returns_404_for_unknown_api() -> TestResult {
    let hub = ApiHarness::new(None)?;

    let (status, headers, body) = hub.req("GET", "/", &[], None).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers.get("content-type").and_then(|v| v.to_str().ok()),
        Some("text/html; charset=utf-8")
    );
    let etag = headers
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .ok_or("missing etag")?
        .to_owned();
    assert!(headers.get("cache-control").is_some());
    assert!(!body.is_empty());

    // Conditional 304 Not Modified
    let (status_304, headers_304, body_304) = hub
        .req("GET", "/sessions", &[("if-none-match", etag.clone())], None)
        .await?;
    assert_eq!(status_304, StatusCode::NOT_MODIFIED);
    assert_eq!(
        headers_304.get("etag").and_then(|v| v.to_str().ok()),
        Some(etag.as_str())
    );
    assert!(headers_304.get("cache-control").is_some());
    assert!(body_304.is_empty());

    // Unknown /api/* paths MUST return 404, never HTML
    for api_path in ["/api", "/api/v1/does-not-exist", "/api/v2/foo"] {
        let (status, _, bytes) = hub.req("GET", api_path, &[], None).await?;
        assert_eq!(status, StatusCode::NOT_FOUND, "{api_path}");
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("<html"), "API path served HTML: {api_path}");
    }
    Ok(())
}

// Covers: R-API-20
#[tokio::test]
async fn server_shuts_down_cleanly_on_shutdown_signal() -> TestResult {
    let hub = ApiHarness::new(None)?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();

    let handle = tokio::spawn(serve_with_shutdown(
        listener,
        hub.state.clone(),
        async move {
            let _ = rx.await;
        },
    ));

    // Confirm server stays running and holds the bound address until signaled
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(!handle.is_finished());
    assert!(tokio::net::TcpListener::bind(addr).await.is_err());

    // Trigger shutdown signal and verify server exits with Ok(()) and releases the port
    let _ = tx.send(());
    tokio::time::timeout(Duration::from_secs(3), handle).await???;
    let rebound = tokio::net::TcpListener::bind(addr).await?;
    drop(rebound);
    Ok(())
}

// Covers: R-API-12 R-BILL-9 R-BILL-1
#[tokio::test]
async fn overview_filters_usage_and_charges_together_ignoring_old_settings() -> TestResult {
    let hub = ApiHarness::new(Some(json!({
        "subscriptions": [{"id":"shared","provider":"openai","plan":"plus"}],
        "usage_mappings": [{"tool":"codex","subscription_id":"shared"}]
    })))?;
    hub.state
        .set_price_catalog(fixed_catalog("m", 10_000_000, 0));
    let (_, secret) = hub.enroll_with_meta("box", None, None, None).await?;
    let mut events = json!([
        event_json(
            Tool::Codex,
            "a",
            "1",
            "m",
            T0 - MIN_US,
            2_000_000,
            0,
            None,
            None,
            false
        )?,
        event_json(
            Tool::Codex,
            "b",
            "2",
            "m",
            T0 - 10 * DAY_US,
            1_000_000,
            0,
            None,
            None,
            false
        )?,
        event_json(
            Tool::Codex,
            "c",
            "3",
            "m",
            T0 - 25 * DAY_US,
            4_000_000,
            0,
            None,
            None,
            false
        )?
    ]);
    events[1]["actual_spend_nanodollars"] = json!(27);
    assert_eq!(hub.ingest(&secret, events).await?.0, StatusCode::OK);
    for (range, cost) in [("24h", 20_000_000_000u64), ("30d", 70_000_000_000)] {
        let (status, _, ov) = hub
            .json_req("GET", &format!("/api/v1/overview?range={range}"), &[], None)
            .await?;
        assert_eq!(status, StatusCode::OK, "{ov}");
        assert_eq!(ov["cost_nanodollars"], cost);
        let expected = if range == "24h" {
            Value::Null
        } else {
            json!("27")
        };
        assert_eq!(ov["actual_spend_nanodollars"], expected);
        for key in [
            "overall_roi_bps",
            "total_plan_price_nanodollars",
            "estimated_api_spend_nanodollars",
            "unknown_billing_tokens",
            "unassigned_tokens",
            "unpriced_api_events",
            "is_current_month",
        ] {
            assert!(ov.get(key).is_none(), "{key} in {ov}");
        }
        let tools = ov["by_tool"].as_array().ok_or("by_tool")?;
        assert!(tools.iter().any(|row| row["tool"] == "codex"));
        for row in tools {
            assert!(row.get("plan_price_nanodollars").is_none());
            assert!(row.get("roi_bps").is_none());
        }
    }
    Ok(())
}

// Covers: R-API-12 R-BILL-1
#[tokio::test]
async fn empty_overview_has_no_reported_charges() -> TestResult {
    let bare = ApiHarness::new(None)?;
    let (status, _, ov) = bare.json_req("GET", "/api/v1/overview", &[], None).await?;
    assert_eq!(status, StatusCode::OK, "{ov}");
    assert!(ov["actual_spend_nanodollars"].is_null());
    assert_eq!(ov["cost_nanodollars"], 0);
    assert_eq!(
        ov["generated_at"],
        json!(Timestamp::from_microsecond(T0)?.to_string())
    );
    Ok(())
}

// Covers: R-API-17 R-RANGE-1
#[tokio::test]
async fn machine_activity_uses_one_selected_window_and_current_status() -> TestResult {
    let hub = ApiHarness::new(None)?;
    hub.state
        .set_price_catalog(fixed_catalog("test-model", 10_000_000, 0));
    let (m1, s1) = hub.enroll_with_meta("box", None, None, None).await?;
    let evs = json!([
        event_json(
            Tool::Codex,
            "s",
            "k1",
            "test-model",
            T0 - 10 * DAY_US,
            1_000_000,
            0,
            None,
            None,
            false
        )?,
        event_json(
            Tool::Codex,
            "s",
            "k2",
            "test-model",
            T0 - 29 * DAY_US,
            2_000_000,
            0,
            None,
            None,
            false
        )?,
        event_json(
            Tool::ClaudeCode,
            "s2",
            "k3",
            "test-model",
            T0 - 40 * DAY_US,
            4_000_000,
            0,
            None,
            None,
            false
        )?,
    ]);
    hub.ingest(&s1, evs).await?;

    for (range, events, tokens) in [
        ("24h", 0, 0u64),
        ("30d", 2, 3_000_000),
        ("all", 3, 7_000_000),
    ] {
        let (status, _, body) = hub
            .json_req("GET", &format!("/api/v1/machines?range={range}"), &[], None)
            .await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        let machine = body["machines"]
            .as_array()
            .and_then(|list| list.iter().find(|m| m["machine_id"] == m1))
            .ok_or("machine m1")?;
        assert_eq!(machine["status"], "online");
        assert_eq!(machine["event_count"], events);
        assert_eq!(machine["total_tokens"], tokens);
        assert_eq!(machine["cost_nanodollars"], tokens * 10_000);
        let tools = machine["active_tools"].as_array().ok_or("active tools")?;
        assert_eq!(tools.contains(&json!("codex")), events > 0);
        assert_eq!(tools.contains(&json!("claude_code")), events == 3);
    }
    Ok(())
}

// Covers: R-API-13
#[tokio::test]
async fn attribution_keys_shares_day_order_and_all_machine_filter_are_exact() -> TestResult {
    let hub = ApiHarness::new(None)?;
    hub.state
        .set_price_catalog(fixed_catalog("test-model", 10_000_000, 0));
    let (machine, s1) = hub.enroll_with_meta("host-a", None, None, None).await?;
    let evs = json!([
        event_json(
            Tool::ClaudeCode,
            "s1",
            "k1",
            "test-model",
            T0 - MIN_US,
            1_000_000,
            3_000_000,
            Some("/work/alpha"),
            None,
            false
        )?,
        event_json(
            Tool::Codex,
            "s2",
            "k2",
            "test-model",
            T0 - DAY_US,
            3_000_000,
            0,
            Some(""),
            None,
            false
        )?,
        event_json(
            Tool::Antigravity,
            "s3",
            "k3",
            "mystery-model",
            T0 - MIN_US,
            1_000,
            3_000,
            None,
            None,
            false
        )?,
    ]);
    hub.ingest(&s1, evs).await?;

    let (status, _, by_project) = hub
        .json_req(
            "GET",
            "/api/v1/attribution?by=project&machine_id=all",
            &[],
            None,
        )
        .await?;
    assert_eq!(status, StatusCode::OK, "{by_project}");
    assert_eq!(
        by_project["total_cost_nanodollars"].as_u64(),
        Some(40_000_000_000)
    );
    let rows = by_project["rows"].as_array().ok_or("rows")?;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["key"], json!("unattributed"));
    assert_eq!(rows[0]["share_bps"].as_u64(), Some(7_500));
    assert_eq!(
        rows[1]["key"],
        json!(format!("local:{machine}:/work/alpha"))
    );
    assert_eq!(rows[1]["label"], json!("work/alpha"));
    assert_eq!(rows[1]["share_bps"].as_u64(), Some(2_500));

    let (status, _, unpriced) = hub
        .json_req(
            "GET",
            "/api/v1/attribution?by=model&tool=antigravity",
            &[],
            None,
        )
        .await?;
    assert_eq!(status, StatusCode::OK, "{unpriced}");
    assert_eq!(unpriced["total_cost_nanodollars"].as_u64(), Some(0));
    assert_eq!(unpriced["rows"][0]["key"], json!("mystery-model"));
    assert_eq!(unpriced["rows"][0]["share_bps"].as_u64(), Some(10_000));

    let (status, _, by_day) = hub
        .json_req("GET", "/api/v1/attribution?by=day", &[], None)
        .await?;
    assert_eq!(status, StatusCode::OK, "{by_day}");
    let day = |us: i64| -> Result<String, Box<dyn Error>> {
        Ok(Timestamp::from_microsecond(us)?
            .strftime("%Y-%m-%d")
            .to_string())
    };
    assert_eq!(by_day["rows"][0]["key"], json!(day(T0 - MIN_US)?));
    assert_eq!(by_day["rows"][1]["key"], json!(day(T0 - DAY_US)?));
    assert_eq!(
        by_day["rows"][1]["cost_nanodollars"].as_u64(),
        Some(30_000_000_000)
    );
    Ok(())
}

// Covers: R-API-14
#[tokio::test]
async fn sessions_filter_by_machine_and_detail_reports_hostname_and_step_durations() -> TestResult {
    let hub = ApiHarness::new(None)?;
    let (m1, s1) = hub.enroll_with_meta("host-one", None, None, None).await?;
    let (_, s2) = hub.enroll_with_meta("host-two", None, None, None).await?;
    hub.ingest(
        &s1,
        json!([
            event_json(
                Tool::ClaudeCode,
                "sess-a",
                "k1",
                "m-a",
                T0 - 10 * MIN_US,
                10,
                0,
                None,
                None,
                false
            )?,
            event_json(
                Tool::ClaudeCode,
                "sess-a",
                "k2",
                "m-a",
                T0 - 5 * MIN_US,
                10,
                0,
                None,
                None,
                false
            )?,
        ]),
    )
    .await?;
    hub.ingest(
        &s2,
        json!([event_json(
            Tool::Codex,
            "sess-b",
            "k3",
            "m-b",
            T0,
            10,
            0,
            None,
            None,
            false
        )?]),
    )
    .await?;

    let (_, _, all) = hub
        .json_req("GET", "/api/v1/sessions?machine_id=all", &[], None)
        .await?;
    assert_eq!(all["total"].as_u64(), Some(2), "{all}");
    let (_, _, only_m1) = hub
        .json_req(
            "GET",
            &format!("/api/v1/sessions?machine_id={m1}"),
            &[],
            None,
        )
        .await?;
    assert_eq!(only_m1["total"].as_u64(), Some(1), "{only_m1}");
    assert_eq!(only_m1["sessions"][0]["session_id"], json!("sess-a"));
    assert_eq!(
        only_m1["sessions"][0]["machine_hostname"],
        json!("host-one")
    );
    assert_eq!(only_m1["sessions"][0]["model"], json!("m-a"));
    assert_eq!(
        only_m1["sessions"][0]["duration_ms"].as_u64(),
        Some(300_000)
    );

    let (status, _, detail) = hub
        .json_req("GET", &format!("/api/v1/sessions/{m1}/sess-a"), &[], None)
        .await?;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(detail["session"]["machine_hostname"], json!("host-one"));
    assert_eq!(detail["steps"][0]["duration_ms"].as_u64(), Some(300_000));
    assert_eq!(detail["steps"][1]["duration_ms"].as_u64(), Some(1_000));
    assert_eq!(detail["steps"][1]["offset_ms"].as_u64(), Some(300_000));
    Ok(())
}

// Covers: R-API-15, R-API-16
#[tokio::test]
async fn trace_search_machine_filter_transcript_hostname_and_project_and_age_deletes() -> TestResult
{
    let hub = ApiHarness::new(None)?;
    let (m1, s1) = hub.enroll_with_meta("trace-one", None, None, None).await?;
    let (_, s2) = hub.enroll_with_meta("trace-two", None, None, None).await?;
    hub.ingest(
        &s1,
        json!([event_json(
            Tool::ClaudeCode,
            "t1",
            "k1",
            "m",
            T0 - 5 * DAY_US,
            10,
            0,
            Some("/w/p1"),
            None,
            false
        )?]),
    )
    .await?;
    hub.ingest(
        &s2,
        json!([event_json(
            Tool::ClaudeCode,
            "t2",
            "k2",
            "m",
            T0 - 5 * DAY_US,
            10,
            0,
            Some("/w/p2"),
            None,
            false
        )?]),
    )
    .await?;
    let raw = b"{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"walrus\"}}\n";
    assert_eq!(
        hub.upload_trace(&s1, Tool::ClaudeCode, "t1", 0, raw)
            .await?,
        StatusCode::OK
    );
    assert_eq!(
        hub.upload_trace(&s2, Tool::ClaudeCode, "t2", 0, raw)
            .await?,
        StatusCode::OK
    );
    hub.state.reindex_traces()?;

    let (_, _, all) = hub
        .json_req(
            "GET",
            "/api/v1/traces/search?q=walrus&machine_id=all",
            &[],
            None,
        )
        .await?;
    assert_eq!(all["total_hits"].as_u64(), Some(2), "{all}");
    let (_, _, only_m1) = hub
        .json_req(
            "GET",
            &format!("/api/v1/traces/search?q=walrus&machine_id={m1}"),
            &[],
            None,
        )
        .await?;
    assert_eq!(only_m1["total_hits"].as_u64(), Some(1), "{only_m1}");
    assert_eq!(only_m1["hits"][0]["machine_hostname"], json!("trace-one"));
    assert_eq!(only_m1["hits"][0]["role"], json!("user"));

    let (_, _, transcript) = hub
        .json_req(
            "GET",
            &format!("/api/v1/traces/sessions/{m1}/t1"),
            &[],
            None,
        )
        .await?;
    assert_eq!(
        transcript["machine_hostname"],
        json!("trace-one"),
        "{transcript}"
    );

    let (status, _, del) = hub
        .json_req(
            "DELETE",
            "/api/v1/traces",
            &[],
            Some(json!({ "project": "/w/p1" })),
        )
        .await?;
    assert_eq!(status, StatusCode::OK, "{del}");
    assert_eq!(del["deleted_chunks"].as_u64(), Some(1));

    let (status, _, del) = hub
        .json_req(
            "DELETE",
            "/api/v1/traces",
            &[],
            Some(json!({ "older_than_days": u64::MAX })),
        )
        .await?;
    assert_eq!(status, StatusCode::OK, "{del}");
    assert_eq!(del["deleted_chunks"].as_u64(), Some(0));

    let (status, _, del) = hub
        .json_req(
            "DELETE",
            "/api/v1/traces",
            &[],
            Some(json!({ "older_than_days": 3 })),
        )
        .await?;
    assert_eq!(status, StatusCode::OK, "{del}");
    assert_eq!(del["deleted_chunks"].as_u64(), Some(1));
    assert!(hub.state.store().list_trace_chunks(None)?.is_empty());
    Ok(())
}

// Covers: R-API-19
#[tokio::test]
async fn spa_fallback_rejects_non_get_methods_for_assets_and_not_modified() -> TestResult {
    let hub = ApiHarness::new(None)?;
    let (_, headers, _) = hub.req("GET", "/", &[], None).await?;
    let etag = headers
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .ok_or("missing etag")?
        .to_owned();
    let (status, _, _) = hub.req("POST", "/", &[], None).await?;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    let (status, _, _) = hub
        .req("POST", "/", &[("if-none-match", etag.clone())], None)
        .await?;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    let (status, _, body) = hub.req("HEAD", "/", &[], None).await?;
    assert_eq!(status, StatusCode::OK);
    assert!(body.is_empty());
    let (status, _, _) = hub
        .req("HEAD", "/", &[("if-none-match", etag)], None)
        .await?;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    Ok(())
}

// Covers: R-API-18
#[tokio::test]
async fn sse_stream_emits_config_changed_when_hub_json_is_edited_on_disk() -> TestResult {
    let hub = ApiHarness::new(None)?;
    let req = Request::builder()
        .method("GET")
        .uri("/api/v1/stream")
        .body(Body::empty())?;
    let Ok(response) = router(hub.state.clone()).oneshot(req).await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut body = response.into_body();

    let path = hub.dir.path().join("config.json");
    let mut cfg: Value = serde_json::from_str(&std::fs::read_to_string(&path)?)?;
    cfg["hub"]["logging"]["traces"] = json!(false);
    std::fs::write(&path, serde_json::to_string_pretty(&cfg)?)?;
    let _ = hub.state.bind_addr();
    let rev = hub.state.active_revision().ok_or("revision")?;

    let mut collected = String::new();
    while !collected.contains("config_changed") {
        match tokio::time::timeout(Duration::from_secs(2), body.frame()).await {
            Ok(Some(Ok(frame))) => {
                if let Some(data) = frame.data_ref() {
                    collected.push_str(&String::from_utf8_lossy(data));
                }
            }
            _ => break,
        }
    }
    assert!(collected.contains("config_changed"), "{collected}");
    assert!(collected.contains(&rev), "{collected}");
    Ok(())
}

// Covers: R-API-20
#[cfg(unix)]
#[test]
fn serve_runs_until_sigterm_then_exits_cleanly() -> TestResult {
    let port = std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port();
    let hub = ApiHarness::new(Some(json!({
        "server": { "url": format!("http://127.0.0.1:{port}") }
    })))?;
    let state = hub.state.clone();
    let handle = std::thread::spawn(move || tokonomi_hub::serve(state).map_err(|e| e.to_string()));

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(!handle.is_finished(), "serve exited before binding");
        assert!(std::time::Instant::now() < deadline, "serve never bound");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(300));
    assert!(!handle.is_finished(), "serve exited without a signal");

    let status = std::process::Command::new("kill")
        .args(["-TERM", &std::process::id().to_string()])
        .status()?;
    assert!(status.success());
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !handle.is_finished() {
        assert!(
            std::time::Instant::now() < deadline,
            "serve ignored SIGTERM"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(handle.join().map_err(|_| "serve panicked")?, Ok(()));
    Ok(())
}

// Covers: R-API-12
#[tokio::test]
async fn overview_reports_auto_review_estimates_separately_from_unpriced_events() -> TestResult {
    let hub = ApiHarness::new(None)?;
    let (_, secret) = hub
        .enroll_with_meta("review-host", None, None, None)
        .await?;
    hub.state
        .set_price_catalog(fixed_catalog("gpt-5.6-luna", 200_000, 1_200_000));
    let ev = event_json(
        Tool::Codex,
        "review",
        "k1",
        "codex-auto-review",
        T0,
        1_000_000,
        0,
        None,
        Some("parent"),
        true,
    )?;
    hub.ingest(&secret, json!([ev])).await?;
    let (_, _, v) = hub
        .json_req("GET", "/api/v1/overview?range=all", &[], None)
        .await?;
    assert_eq!(v["auto_review_estimates"]["gpt-5.6-luna"], 1);
    assert_eq!(v["unpriced_events"], 0);
    assert_eq!(v["cost_nanodollars"], 200_000_000);
    Ok(())
}

#[path = "contracts/billing.rs"]
mod billing;
#[path = "contracts/integrations.rs"]
mod integrations;

#[path = "contracts/activity.rs"]
mod activity;

#[path = "contracts/progress.rs"]
mod progress;

// Covers: R-STOR-18, R-STOR-30, R-LFT-17, R-HUB-3
#[tokio::test]
async fn hub_archives_the_exact_uploaded_trace_even_on_replay() -> TestResult {
    let hub = ApiHarness::new(None)?;
    let (id, secret) = hub.enroll_with_meta("laptop", None, None, None).await?;
    let raw = b"{\"type\":\"user\",\"message\":{\"content\":\"tks_fixture API_KEY=example\"}}\r\n";
    for _ in 0..2 {
        assert_eq!(
            hub.upload_trace(&secret, Tool::ClaudeCode, "s", 0, raw)
                .await?,
            StatusCode::OK
        );
    }
    let chunks = hub.state.store().list_trace_chunks(Some(&id))?;
    assert_eq!(chunks.len(), 1);
    let bytes = std::fs::read(hub.dir.path().join(&chunks[0].blob_key))?;
    assert_eq!(bytes, encode_chunk(raw)?.compressed);
    assert_eq!(tokonomi_core::trace::decode_chunk(&bytes)?, raw);
    Ok(())
}

// Covers: R-CFG-42
#[tokio::test]
async fn heartbeat_omits_obsolete_redaction_policy() -> TestResult {
    let hub = ApiHarness::new(None)?;
    let (_, secret) = hub.enroll_with_meta("laptop", None, None, None).await?;
    let (status, _, body) = hub
        .json_req(
            "POST",
            "/api/v1/agent/heartbeat",
            &[("authorization", format!("Bearer {secret}"))],
            Some(json!({})),
        )
        .await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["collection_policy"]["traces"], true);
    assert!(body["collection_policy"].get("redaction").is_none());
    Ok(())
}

#[path = "contracts/calculations.rs"]
mod calculations;
