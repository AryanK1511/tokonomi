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
    use axum::http::{StatusCode, header};
    // Never accept a command, a file path or a chain request from the browser.
    let Ok(addr) = state.bind_addr().parse::<std::net::SocketAddr>() else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    if !addr.ip().is_loopback()
        || (host != addr.to_string() && host != format!("localhost:{}", addr.port()))
        || !headers
            .get(header::ORIGIN)
            .is_some_and(|s| s == format!("http://{host}").as_str())
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if setup(&state, true) == "configured" {
        Json(true).into_response()
    } else {
        StatusCode::CONFLICT.into_response()
    }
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
