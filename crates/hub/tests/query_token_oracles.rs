use std::sync::{Arc, Mutex};

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use jiff::Timestamp;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent};
use tokonomi_core::trace::encode_chunk;
use tokonomi_hub::{Clock, HubState, QueryTokenScope, router};
use tower::ServiceExt;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[derive(Debug)]
struct FixedClock(i64);

impl Clock for FixedClock {
    fn now_us(&self) -> i64 {
        self.0
    }
}

fn sample_event(
    event_id: &str,
    tool: Tool,
    session_id: &str,
    model: &str,
    project: Option<&str>,
    ts_us: i64,
) -> Result<UsageEvent, Box<dyn std::error::Error>> {
    Ok(UsageEvent {
        event_id: event_id.to_owned(),
        tool,
        model: model.to_owned(),
        session_id: session_id.to_owned(),
        is_subagent: false,
        subagent_id: None,
        timestamp: Timestamp::from_microsecond(ts_us)?,
        tokens: TokenCounts {
            input_tokens: 1_000,
            output_tokens: 250,
            thinking_tokens: 0,
            cache_read_tokens: 0,
            cache_write_5m_tokens: 0,
            cache_write_1h_tokens: 0,
        },
        project: project.map(str::to_owned),
        parent_session_id: None,
        provider: Some("anthropic".to_owned()),
        response_hash: None,
        actual_spend_nanodollars: None,
        billing_observed_us: None,
    })
}

fn setup_hub() -> Result<(TempDir, HubState, String), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let now_us = 1_760_000_000_000_000_i64;
    let state = HubState::open(
        &dir.path().join("tokonomi.sqlite"),
        Arc::new(FixedClock(now_us)),
        Arc::new(Mutex::new(Vec::<u8>::new())),
    )?;
    let local_id = state.local_machine_id().to_owned();
    let ev1 = sample_event(
        "ev-trace",
        Tool::ClaudeCode,
        "sess-secret-trace",
        "claude-sonnet-4-5",
        Some("github.com/org/alpha"),
        now_us - 60_000_000,
    )?;
    let ev2 = sample_event(
        "ev-meta",
        Tool::Codex,
        "sess-meta-only",
        "gpt-5.2-codex",
        Some("github.com/org/billing-app"),
        now_us - 30_000_000,
    )?;
    state.store().ingest_events(&local_id, &[ev1, ev2])?;

    let raw_trace = concat!(
        r#"{"type":"user","timestamp":"2025-10-09T08:52:00Z","message":{"role":"user","content":"Investigate secret-canary-phrase-991 in auth middleware"}}"#,
        "\n",
        r#"{"type":"assistant","timestamp":"2025-10-09T08:52:05Z","message":{"role":"assistant","model":"claude-sonnet-4-5","content":"Found the issue in auth middleware."}}"#,
        "\n"
    );
    let encoded = encode_chunk(raw_trace.as_bytes())?;
    state.store().put_trace_chunk(
        &tokonomi_store::hub::LocalFsBlobStore::new(dir.path()),
        &tokonomi_store::hub::ChunkUpload {
            machine_id: local_id.clone(),
            tool: Tool::ClaudeCode,
            session_id: "sess-secret-trace".to_owned(),
            source_hash: "a".repeat(64),
            seq: 0,
            sha256: encoded.sha256,
            compressed: encoded.compressed,
            parser_version: 1,
        },
    )?;
    state.reindex_traces()?;
    Ok((dir, state, local_id))
}

async fn send_bearer(
    app: &axum::Router,
    method: &str,
    uri: &str,
    token: &str,
) -> Result<(StatusCode, Value), Box<dyn std::error::Error>> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"));
    if method != "GET" && method != "HEAD" {
        builder = builder.header("x-tokonomi-request", "1");
    }
    let res = app.clone().oneshot(builder.body(Body::empty())?).await?;
    let status = res.status();
    let bytes = to_bytes(res.into_body(), 1024 * 1024).await?;
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    };
    Ok((status, body))
}

// Covers: R-QRY-1
#[test]
fn query_tokens_persist_only_digests_and_support_listing_and_revocation() -> TestResult {
    let (dir, state, _) = setup_hub()?;
    let analytics = state.create_query_token(Some("ci-agent"), false)?;
    let traces = state.create_query_token(Some("debug-agent"), true)?;

    assert!(analytics.token.starts_with("tkq_"));
    assert_eq!(analytics.token.len(), 4 + 43);
    assert!(analytics.token_id.starts_with("q_"));
    assert_eq!(analytics.token_id.len(), 2 + 22);
    assert_eq!(analytics.scope, QueryTokenScope::Analytics);
    assert_eq!(traces.scope, QueryTokenScope::AnalyticsTraces);
    assert!(!format!("{analytics:?}").contains(&analytics.token));

    // Plaintext tokens must never appear in SQLite bytes.
    let db_bytes = std::fs::read(dir.path().join("tokonomi.sqlite"))?;
    assert!(
        !db_bytes
            .windows(analytics.token.len())
            .any(|w| w == analytics.token.as_bytes())
    );
    assert!(
        !db_bytes
            .windows(traces.token.len())
            .any(|w| w == traces.token.as_bytes())
    );

    let list = state.list_query_tokens()?;
    assert_eq!(list.len(), 2);
    let analytics_row = list
        .iter()
        .find(|row| row.token_id == analytics.token_id)
        .ok_or("missing analytics row")?;
    assert_eq!(analytics_row.label, "ci-agent");
    assert_eq!(analytics_row.scope, QueryTokenScope::Analytics);
    assert!(analytics_row.revoked_at_us.is_none());

    assert!(!state.revoke_query_token("q_does_not_exist")?);
    assert!(state.revoke_query_token(&analytics.token_id)?);
    let after = state.list_query_tokens()?;
    assert!(
        after
            .iter()
            .find(|row| row.token_id == analytics.token_id)
            .ok_or("missing analytics row after revoke")?
            .revoked_at_us
            .is_some()
    );
    assert!(
        after
            .iter()
            .find(|row| row.token_id == traces.token_id)
            .ok_or("missing traces row after revoke")?
            .revoked_at_us
            .is_none()
    );
    Ok(())
}

// Covers: R-QRY-2 R-PLAN-8
#[tokio::test]
async fn query_tokens_enforce_read_only_route_matrix_and_revocation() -> TestResult {
    let (_dir, state, local_id) = setup_hub()?;
    let analytics = state.create_query_token(Some("reader"), false)?;
    let traces = state.create_query_token(Some("full-reader"), true)?;
    let app = router(state.clone());

    // Unknown tkq_ token gets 401.
    let (status, _) =
        send_bearer(&app, "GET", "/api/v1/overview", "tkq_unknown_token_value").await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Allowed analytics read routes return 200 for both scopes.
    let session_detail = format!("/api/v1/sessions/{local_id}/sess-secret-trace");
    for path in [
        "/api/v1/overview",
        "/api/v1/attribution?by=project",
        "/api/v1/sessions",
        session_detail.as_str(),
        "/api/v1/machines",
        "/api/v1/progress",
        "/api/v1/plan-usage",
        "/api/v1/integrations",
    ] {
        for tok in [&analytics.token, &traces.token] {
            let (status, _) = send_bearer(&app, "GET", path, tok).await?;
            assert_eq!(status, StatusCode::OK, "expected 200 for {path}");
        }
    }

    // Anonymous auth/status stays 200 (R-ACCESS-1), while query tokens get 403 on all auth routes and non-GET methods (R-QRY-2).
    let anon = app
        .clone()
        .oneshot(Request::get("/api/v1/auth/status").body(Body::empty())?)
        .await?;
    assert_eq!(anon.status(), StatusCode::OK);
    let anon_body: Value = serde_json::from_slice(&to_bytes(anon.into_body(), 65536).await?)?;
    assert_eq!(anon_body, json!({ "status": "setup_required" }));

    // Admin, config, local-integration settings, auth, SSE, non-GET (including HEAD), and write routes return 403 for both scopes.
    let delete_machine = format!("/api/v1/machines/{local_id}");
    for (method, path) in [
        ("HEAD", "/api/v1/overview"),
        ("POST", "/api/v1/plan-usage/claude"),
        ("GET", "/api/v1/auth/status"),
        ("POST", "/api/v1/auth/login"),
        ("POST", "/api/v1/auth/setup"),
        ("GET", "/api/v1/config"),
        ("PUT", "/api/v1/config"),
        ("GET", "/api/v1/integrations/codex"),
        ("PUT", "/api/v1/integrations/codex"),
        ("GET", "/api/v1/stream"),
        ("GET", "/api/v1/auth/account"),
        ("GET", "/api/v1/auth/sessions"),
        ("POST", "/api/v1/join-tokens"),
        ("DELETE", delete_machine.as_str()),
        ("DELETE", "/api/v1/traces"),
        ("POST", "/api/v1/auth/logout"),
    ] {
        for tok in [&analytics.token, &traces.token] {
            let (status, _) = send_bearer(&app, method, path, tok).await?;
            assert_eq!(
                status,
                StatusCode::FORBIDDEN,
                "expected 403 for {method} {path}"
            );
        }
    }

    // Query tokens cannot access Agent ingestion endpoints either (401).
    let (status, _) = send_bearer(&app, "POST", "/api/v1/agent/heartbeat", &traces.token).await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Revoking immediately rejects subsequent requests with 401.
    assert!(state.revoke_query_token(&analytics.token_id)?);
    let (status, _) = send_bearer(&app, "GET", "/api/v1/overview", &analytics.token).await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    Ok(())
}

// Covers: R-QRY-3 R-QRY-4
#[tokio::test]
async fn trace_search_and_retrieval_enforce_explicit_trace_scope() -> TestResult {
    let (_dir, state, local_id) = setup_hub()?;
    let analytics = state.create_query_token(Some("analytics-only"), false)?;
    let traces = state.create_query_token(Some("with-traces"), true)?;
    let app = router(state.clone());

    let trace_url = format!("/api/v1/traces/sessions/{local_id}/sess-secret-trace");

    // Analytics-only token: metadata-only search hides trace-only terms and blocks trace routes with 403.
    let (status, body) = send_bearer(
        &app,
        "GET",
        "/api/v1/sessions?q=secret-canary-phrase-991",
        &analytics.token,
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], json!(0));
    assert_eq!(body["sessions"], json!([]));
    assert_eq!(body["matches_truncated"], json!(false));

    // Metadata search still works for analytics-only token without transcript matches.
    let (status, body) = send_bearer(
        &app,
        "GET",
        "/api/v1/sessions?q=billing-app",
        &analytics.token,
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], json!(1));
    assert_eq!(body["sessions"][0]["session_id"], json!("sess-meta-only"));
    assert_eq!(body["sessions"][0]["matches"], json!([]));

    let (status, _) = send_bearer(
        &app,
        "GET",
        "/api/v1/traces/search?q=secret-canary-phrase-991",
        &analytics.token,
    )
    .await?;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _) = send_bearer(&app, "GET", &trace_url, &analytics.token).await?;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Traces-scoped token: full search and transcript retrieval succeed.
    let (status, body) = send_bearer(
        &app,
        "GET",
        "/api/v1/sessions?q=secret-canary-phrase-991",
        &traces.token,
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], json!(1));
    assert_eq!(
        body["sessions"][0]["session_id"],
        json!("sess-secret-trace")
    );
    assert!(
        !body["sessions"][0]["matches"]
            .as_array()
            .ok_or("matches array")?
            .is_empty()
    );

    let (status, body) = send_bearer(
        &app,
        "GET",
        "/api/v1/traces/search?q=secret-canary-phrase-991",
        &traces.token,
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], json!(1));
    assert_eq!(
        body["sessions"][0]["session_id"],
        json!("sess-secret-trace")
    );
    assert_eq!(body["sessions"][0]["matches"][0]["turn_index"], json!(0));

    // Trace search excludes metadata-only hits and rejects blank q with 400.
    let (status, body) = send_bearer(
        &app,
        "GET",
        "/api/v1/traces/search?q=billing-app",
        &traces.token,
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], json!(0));

    let (status, _) = send_bearer(&app, "GET", "/api/v1/traces/search", &traces.token).await?;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) =
        send_bearer(&app, "GET", "/api/v1/traces/search?q=%20%20", &traces.token).await?;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, body) = send_bearer(&app, "GET", &trace_url, &traces.token).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["session_id"], json!("sess-secret-trace"));
    assert_eq!(body["turn_count"], json!(2));
    Ok(())
}
