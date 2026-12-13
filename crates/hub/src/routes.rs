use axum::Router;
use axum::routing::{delete, get, post};

use crate::config::{get_config_route, put_config_route};
use crate::enrollment::{create_join_token_route, enroll_route, revoke_machine_route};
use crate::ingest::{heartbeat_route, ingest_route, trace_chunks_route};
use crate::{HubState, api, sse};

// shortcut: Diesel calls run on the async worker behind one mutex; move to spawn_blocking if Hub latency matters.
pub fn router(state: HubState) -> Router {
    Router::new()
        .route("/api/v1/join-tokens", post(create_join_token_route))
        .route("/api/v1/machines", get(api::machines_route))
        .route(
            "/api/v1/machines/{machine_id}",
            delete(revoke_machine_route),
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
        .route("/api/v1/agent/enroll", post(enroll_route))
        .route("/api/v1/agent/heartbeat", post(heartbeat_route))
        .route("/api/v1/agent/ingest", post(ingest_route))
        .route("/api/v1/agent/traces/chunks", post(trace_chunks_route))
        .route(
            "/api/v1/config",
            get(get_config_route).put(put_config_route),
        )
        .fallback(api::spa_fallback_route)
        .with_state(state)
}
