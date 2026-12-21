use axum::extract::DefaultBodyLimit;
use axum::routing::{delete, get, post};
use axum::{Router, middleware};
use tokonomi_core::trace::MAX_LINE_BYTES;

use crate::config::{get_config_route, put_config_route};
use crate::enrollment::{create_join_token_route, enroll_route, revoke_machine_route};
use crate::ingest::{heartbeat_route, ingest_route, trace_chunks_route};
use crate::{HubState, api, browser, owner, sse};

// Allow a maximum line, its LF and headroom for zstd framing and expansion.
const TRACE_BODY_LIMIT: usize = MAX_LINE_BYTES + 1 + 1024 * 1024;

// shortcut: Diesel calls run on the async worker behind one mutex; move to spawn_blocking if Hub latency matters.
pub fn router(state: HubState) -> Router {
    Router::new()
        .route("/api/v1/join-tokens", post(create_join_token_route))
        .route("/api/v1/progress", get(api::progress::progress_route))
        .route("/api/v1/machines", get(api::machines_route))
        .route(
            "/api/v1/machines/{machine_id}",
            delete(revoke_machine_route),
        )
        .route("/api/v1/integrations", get(api::integrations_route))
        .route(
            "/api/v1/integrations/{id}",
            get(api::integration_route).put(api::update_integration_route),
        )
        .route("/api/v1/plan-usage", get(api::limits::plan_usage))
        .route(
            "/api/v1/plan-usage/claude",
            post(api::limits::enable_claude),
        )
        .route(
            "/api/v1/plan-usage/claude/refresh",
            post(api::limits::refresh_claude),
        )
        .route("/api/v1/overview", get(api::overview_route))
        .route("/api/v1/attribution", get(api::attribution_route))
        .route("/api/v1/sessions", get(api::sessions_route))
        .route(
            "/api/v1/sessions/{machine_id}/{session_id}",
            get(api::session_detail_route),
        )
        .route("/api/v1/traces/search", get(api::trace_search_route))
        .route(
            "/api/v1/traces/sessions/{machine_id}/{session_id}",
            get(api::trace_session_route),
        )
        .route("/api/v1/traces", delete(api::delete_traces_route))
        .route("/api/v1/stream", get(sse::stream_route))
        .route(
            "/api/v1/config",
            get(get_config_route).put(put_config_route),
        )
        .route(
            "/api/v1/auth/account",
            get(owner::account).patch(owner::update),
        )
        .route("/api/v1/auth/sessions", get(browser::list))
        .route("/api/v1/auth/sessions/{id}", delete(browser::revoke))
        .route("/api/v1/auth/logout", post(browser::logout))
        .route("/api/v1/auth/status", get(browser::status))
        .route("/api/v1/auth/setup", post(owner::setup))
        .route("/api/v1/auth/login", post(owner::login))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            browser::guard,
        ))
        .route("/api/v1/agent/enroll", post(enroll_route))
        .route(
            "/api/v1/agent/traces/titles",
            post(crate::ingest::title_route).layer(DefaultBodyLimit::max(16384)),
        )
        .route("/api/v1/agent/heartbeat", post(heartbeat_route))
        .route("/api/v1/agent/ingest", post(ingest_route))
        .route(
            "/api/v1/agent/traces/chunks",
            post(trace_chunks_route).layer(DefaultBodyLimit::max(TRACE_BODY_LIMIT)),
        )
        .fallback(api::spa_fallback_route)
        .with_state(state)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use axum::http::{Request, StatusCode};
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex};
    use tokonomi_core::trace::encode_chunk;
    use tower::ServiceExt;

    pub(crate) async fn owner_cookie(
        state: &HubState,
    ) -> Result<String, Box<dyn std::error::Error>> {
        let credentials = serde_json::json!({
            "setup_code":state.issue_setup_code()?,
            "name":"Test","email":"test@example.test","password":"Localpass1",
        });
        let setup = Request::post("/api/v1/auth/setup")
            .header("content-type", "application/json")
            .header("x-tokonomi-request", "1")
            .body(Body::from(credentials.to_string()))?;
        let response = router(state.clone()).oneshot(setup).await?;
        assert_eq!(response.status(), 201);
        let cookie = response.headers()["set-cookie"]
            .to_str()?
            .split(';')
            .next()
            .ok_or("cookie")?;
        Ok(cookie.to_owned())
    }

    // Covers: R-CAT-1 R-CAT-5 R-INIT-3
    #[tokio::test]
    async fn only_local_settings_include_manifest_paths() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = tempfile::tempdir()?;
        let state = HubState::open(
            &dir.path().join("tokonomi.sqlite"),
            Arc::new(crate::SystemClock),
            Arc::new(Mutex::new(Vec::<u8>::new())),
        )?;
        let cookie = owner_cookie(&state).await?;
        let app = router(state);
        let get = async |path: &str| -> Result<Value, Box<dyn std::error::Error>> {
            let response = app
                .clone()
                .oneshot(
                    Request::get(path)
                        .header("cookie", &cookie)
                        .body(Body::empty())?,
                )
                .await?;
            Ok(serde_json::from_slice(
                &to_bytes(response.into_body(), 1024 * 1024).await?,
            )?)
        };
        let home = std::env::home_dir().ok_or("missing home")?;
        let settings = get("/api/v1/integrations/codex").await?;
        assert!(settings["dirs"].is_null());
        assert_eq!(
            settings["default_dirs"],
            json!([
                home.join(".codex/sessions"),
                home.join(".codex/archived_sessions")
            ])
        );
        let catalog = get("/api/v1/integrations").await?;
        assert!(catalog["integrations"].is_array());
        assert!(!catalog.to_string().contains(".codex/"));
        Ok(())
    }

    // Covers: R-CFG-16 R-LFT-8
    #[tokio::test]
    async fn sparse_put_reports_original_error_location() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("config.json");
        let state = HubState::open(
            &dir.path().join("tokonomi.sqlite"),
            Arc::new(crate::SystemClock),
            Arc::new(Mutex::new(Vec::<u8>::new())),
        )?
        .with_config(&path)?;
        let before = std::fs::read(&path)?;
        let request = Request::put("/api/v1/config")
            .header("cookie", owner_cookie(&state).await?)
            .header("x-tokonomi-request", "1")
            .header(
                "if-match",
                state.active_revision().ok_or("missing revision")?,
            )
            .body(Body::from(r#"{ "bogus": 1, "hub": {} }"#))?;
        let response = router(state).oneshot(request).await?;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let error: Value = serde_json::from_slice(&to_bytes(response.into_body(), 8192).await?)?;
        assert!(
            error["error"]
                .as_str()
                .is_some_and(|e| e.contains("line 1 column 9"))
        );
        assert_eq!(std::fs::read(path)?, before);
        Ok(())
    }

    // Covers: R-HUB-3, R-STOR-12, R-STOR-30
    #[tokio::test]
    async fn only_trace_uploads_accept_large_bodies() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let state = HubState::open(
            &dir.path().join("tokonomi.sqlite"),
            Arc::new(crate::SystemClock),
            Arc::new(Mutex::new(Vec::<u8>::new())),
        )?;
        let token = state.create_join_token(None)?;
        let app = router(state.clone());
        let enrollment = app
            .clone()
            .oneshot(
                Request::post("/api/v1/agent/enroll")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"join_token":token.join_token,"hostname":"box"}).to_string(),
                    ))?,
            )
            .await?;
        let credentials: Value =
            serde_json::from_slice(&to_bytes(enrollment.into_body(), 8192).await?)?;
        let secret = credentials["machine_secret"]
            .as_str()
            .ok_or("missing secret")?;

        let mut raw = br#"{"type":"user","message":{"role":"user","content":""#.to_vec();
        let mut seed = 42u32;
        for _ in 0..(4 * 1024 * 1024) {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            raw.push(b'A' + (seed >> 27) as u8);
        }
        raw.extend_from_slice(b"\"}}\n");
        let encoded = encode_chunk(&raw)?;
        assert!(encoded.compressed.len() > 2 * 1024 * 1024);
        let request = |path, body| {
            Request::post(path)
                .header("authorization", format!("Bearer {secret}"))
                .header("content-type", "application/zstd")
                .header("x-tokonomi-tool", "claude_code")
                .header("x-tokonomi-session-id", "session")
                .header("x-tokonomi-source-hash", "a".repeat(64))
                .header("x-tokonomi-seq", "0")
                .header(
                    "x-tokonomi-trace-title",
                    tokonomi_core::trace::TraceTitle::new("Test upload", true)
                        .unwrap()
                        .header(),
                )
                .header("x-tokonomi-sha256", &encoded.sha256)
                .body(Body::from(body))
        };
        let path = "/api/v1/agent/traces/chunks";
        // At the limit, the mismatched checksum must reach ingest validation.
        let limit = 17 * 1024 * 1024 + 1;
        let response = app
            .clone()
            .oneshot(request(path, vec![0u8; limit])?)
            .await?;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        for (uri, size) in [
            (path, limit + 1),
            ("/api/v1/agent/ingest", 2 * 1024 * 1024 + 1),
        ] {
            let response = app.clone().oneshot(request(uri, vec![0u8; size])?).await?;
            assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
        }
        assert!(state.store().list_trace_chunks(None)?.is_empty());
        assert!(state.store().trace_titles()?.is_empty());
        let response = app.oneshot(request(path, encoded.compressed)?).await?;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            state.store().list_trace_chunks(None)?[0].sha256,
            encoded.sha256
        );
        let titles = state.store().trace_titles()?;
        let machine = credentials["machine_id"]
            .as_str()
            .ok_or("missing machine")?;
        assert_eq!(
            titles[&(
                machine.to_owned(),
                tokonomi_core::model::Tool::ClaudeCode,
                "session".into()
            )],
            "Test upload"
        );
        Ok(())
    }
}
