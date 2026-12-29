use crate::{HubState, error_response, store_err};
use axum::{
    Json,
    extract::State,
    response::{IntoResponse, Response},
};

#[derive(serde::Serialize, ts_rs::TS)]
#[ts(export)]
struct PlanCycle {
    tool: String,
    profile: i64,
    minutes: i64,
    observed: i64,
    resets: i64,
    used_bps: i64,
    peak_bps: i64,
}

#[derive(serde::Serialize, ts_rs::TS)]
#[ts(export)]
struct PlanReport {
    cycles: Vec<PlanCycle>,
    claude_setup: String,
    claude_seen: Option<i64>,
    claude_supplied: bool,
}

fn setup(state: &HubState, enable: bool) -> &'static str {
    let Some(action) = state.claude_setup else {
        return "manual";
    };
    if !state.with_active(|c| c.server_url.starts_with("http://")) {
        return "manual";
    }
    if !state.local_collection_enabled()
        || !state.with_document(|c| c.sources.enabled(tokonomi_core::model::Tool::ClaudeCode))
    {
        return "disabled";
    }
    action(enable)
}

pub(crate) async fn enable_claude(
    State(state): State<HubState>,
    headers: axum::http::HeaderMap,
) -> Response {
    use axum::http::StatusCode;
    if !local_origin(&state, &headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if setup(&state, true) == "configured" {
        Json(true).into_response()
    } else {
        StatusCode::CONFLICT.into_response()
    }
}

fn local_origin(state: &HubState, headers: &axum::http::HeaderMap) -> bool {
    use axum::http::header;
    // Never accept a command, a file path or a chain request from the browser.
    let Ok(addr) = state.bind_addr().parse::<std::net::SocketAddr>() else {
        return false;
    };
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    addr.ip().is_loopback()
        && (host == addr.to_string() || host == format!("localhost:{}", addr.port()))
        && headers
            .get(header::ORIGIN)
            .is_some_and(|s| s == format!("http://{host}").as_str())
}

pub(crate) async fn plan_usage(State(state): State<HubState>) -> Response {
    let line = match state.store.status_line() {
        Ok(v) => v,
        Err(e) => return error_response(&store_err(e)),
    };
    match state.store.plan_usage(state.clock.now_us() / 1_000_000) {
        Ok(rows) => Json(PlanReport {
            claude_setup: setup(&state, false).to_owned(),
            claude_seen: line.map(|r| r.0),
            claude_supplied: line.is_some_and(|r| r.1),
            cycles: rows
                .into_iter()
                .map(|(s, peak)| PlanCycle {
                    tool: s.tool,
                    profile: s.profile,
                    minutes: s.minutes,
                    observed: s.observed,
                    resets: s.resets,
                    used_bps: s.used_bps,
                    peak_bps: peak,
                })
                .collect::<Vec<_>>(),
        })
        .into_response(),
        Err(e) => error_response(&store_err(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{Body, to_bytes},
        http::{HeaderMap, Request, StatusCode},
    };
    use std::sync::{Arc, Mutex};
    use tower::ServiceExt;

    // Covers: R-NAV-2
    #[tokio::test]
    async fn reading_saved_windows_does_not_start_agents_or_change_setup()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let state = HubState::open(
            &dir.path().join("db"),
            Arc::new(crate::SystemClock),
            Arc::new(Mutex::new(Vec::<u8>::new())),
        )?
        .with_claude_setup(|enable| if enable { "configured" } else { "available" });
        let cookie = crate::routes::tests::owner_cookie(&state).await?;
        let now = state.clock.now_us() / 1_000_000;
        for t in [now - 1, now + 100] {
            state
                .store
                .record_plan_usage(&[tokonomi_store::PlanUsage::new(
                    tokonomi_core::model::Tool::Codex,
                    300,
                    t,
                    t + 200,
                    1234,
                )
                .ok_or("sample")?])?;
        }
        let app = crate::routes::router(state.clone());
        let response = app
            .clone()
            .oneshot(
                Request::get("/api/v1/plan-usage")
                    .header("cookie", &cookie)
                    .body(Body::empty())?,
            )
            .await?;
        let value: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await?)?;
        assert_eq!(value["cycles"].as_array().ok_or("cycles")?.len(), 1);
        assert_eq!(value["cycles"][0]["observed"], now - 1);
        assert_eq!(value["claude_setup"], "available");
        let response = app
            .oneshot(
                Request::post("/api/v1/plan-usage/claude/refresh")
                    .header("cookie", cookie)
                    .header("x-tokonomi-request", "1")
                    .body(Body::empty())?,
            )
            .await?;
        assert!(matches!(
            response.status(),
            StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
        ));
        let addr = state.bind_addr();
        let port = addr.parse::<std::net::SocketAddr>()?.port();
        let headers = |host: &str,
                       origin: &str|
         -> Result<HeaderMap, axum::http::header::InvalidHeaderValue> {
            let mut headers = HeaderMap::new();
            headers.insert("host", host.parse()?);
            headers.insert("origin", format!("http://{origin}").parse()?);
            Ok(headers)
        };
        let localhost = format!("localhost:{port}");
        for host in [&addr, &localhost] {
            let body = enable_claude(State(state.clone()), headers(host, host)?).await;
            assert_eq!(to_bytes(body.into_body(), 100).await?.as_ref(), b"true");
        }
        for (host, origin) in [("other", "other"), (&addr, "other")] {
            assert_eq!(
                enable_claude(State(state.clone()), headers(host, origin)?)
                    .await
                    .status(),
                StatusCode::FORBIDDEN
            );
        }
        let blocked = state.clone().with_claude_setup(|_| "existing");
        assert_eq!(
            enable_claude(State(blocked), headers(&addr, &addr)?)
                .await
                .status(),
            StatusCode::CONFLICT
        );
        let cfg = dir.path().join("config.json");
        for (document, expected) in [
            (r#"{"hub":{"local_collection":false}}"#, "disabled"),
            (
                r#"{"sources":{"claude_code":{"enabled":false}}}"#,
                "disabled",
            ),
            (
                r#"{"hub":{"server":{"url":"https://example.test"}}}"#,
                "manual",
            ),
        ] {
            std::fs::write(&cfg, document)?;
            let restricted = state.clone().with_config(&cfg)?;
            assert_eq!(setup(&restricted, true), expected);
        }
        Ok(())
    }
}
