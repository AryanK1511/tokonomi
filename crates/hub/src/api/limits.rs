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
    claude_refresh: bool,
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

fn can_refresh(state: &HubState) -> bool {
    state.claude_refresh.is_some()
        && state.local_collection_enabled()
        && state.with_active(|c| c.server_url.starts_with("http://"))
        && state.with_document(|c| c.sources.enabled(tokonomi_core::model::Tool::ClaudeCode))
}

pub(crate) async fn refresh_claude(
    State(state): State<HubState>,
    headers: axum::http::HeaderMap,
) -> Response {
    use axum::http::StatusCode;
    if !local_origin(&state, &headers) || !can_refresh(&state) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let result = tokio::task::spawn_blocking(move || {
        let _guard = state
            .refresh_lock
            .try_lock()
            .map_err(|_| "A Claude refresh is already running.")?;
        let read = state
            .claude_refresh
            .ok_or("Claude refresh is unavailable.")?;
        let rows = read()?;
        if !can_refresh(&state) {
            return Err("Local collection was disabled.");
        }
        state
            .store
            .record_plan_usage(&rows)
            .map_err(|_| "Could not save the Claude reading.")
    })
    .await;
    match result {
        Ok(outcome) => Json(outcome.err()).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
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
            claude_refresh: can_refresh(&state),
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
