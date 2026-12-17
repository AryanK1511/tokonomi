use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;
use tokonomi_core::config::CollectionPolicy;
use tokonomi_core::model::UsageEvent;
use tokonomi_store::hub::ChunkUpload;

use crate::api::format_ts_us;
use crate::auth::authenticated;
use crate::sse::HubStreamEvent;
use crate::{HubState, error_response, store_err};

fn policy_response(policy: &CollectionPolicy) -> Response {
    (StatusCode::OK, Json(json!({ "collection_policy": policy }))).into_response()
}

#[derive(Default, Deserialize)]
struct HeartbeatRequest {
    progress: Option<tokonomi_core::progress::CollectionProgress>,
    integrations: Option<Vec<tokonomi_core::inventory::InventoryItem>>,
    os: Option<String>,
    arch: Option<String>,
    agent_version: Option<String>,
}

pub(super) async fn heartbeat_route(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let machine_id = match authenticated(&state, &headers) {
        Ok(id) => id,
        Err(response) => return response,
    };
    let req = if body.iter().all(u8::is_ascii_whitespace) {
        HeartbeatRequest::default()
    } else {
        match serde_json::from_slice::<HeartbeatRequest>(&body) {
            Ok(req) => req,
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": err.to_string() })),
                )
                    .into_response();
            }
        }
    };
    if req.progress.as_ref().is_some_and(|p| {
        p.tools.values().any(|t| {
            t.usage.processed > t.usage.total
                || t.capture.processed > t.capture.total
                || t.usage_sync.is_none()
                || t.trace_sync.is_none()
        })
    }) {
        return (StatusCode::BAD_REQUEST, "invalid progress").into_response();
    }
    if let Some(mut items) = req.integrations {
        if let Err(err) = tokonomi_integrations::registry::validate_inventory(&mut items) {
            return (StatusCode::BAD_REQUEST, Json(json!({"error":err}))).into_response();
        }
        if let Err(err) = state.store.set_inventory(&machine_id, &items) {
            return error_response(&store_err(err));
        }
    }
    let now = state.clock.now_us();
    if let Err(err) = state.store.record_machine_seen(
        &machine_id,
        now,
        req.os.as_deref(),
        req.arch.as_deref(),
        req.agent_version.as_deref(),
    ) {
        return error_response(&store_err(err));
    }
    if let Some(progress) = req.progress {
        state.record_progress(&machine_id, progress);
    }
    state.events.send(HubStreamEvent::machine_heartbeat(
        format_ts_us(now),
        machine_id.clone(),
    ));
    policy_response(&state.collection_policy(&machine_id))
}

#[derive(Deserialize)]
struct IngestRequest {
    #[serde(default)]
    events: Vec<IncomingUsage>,
    #[serde(default)]
    corrections: Vec<tokonomi_store::Correction>,
}

#[derive(Deserialize)]
struct IncomingUsage {
    #[serde(flatten)]
    event: UsageEvent,
    response_identity: Option<String>,
    origin_machine_id: Option<String>,
}

pub(super) async fn ingest_route(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let machine_id = match authenticated(&state, &headers) {
        Ok(id) => id,
        Err(response) => return response,
    };
    let request: IngestRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(err) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": err.to_string() })),
            )
                .into_response();
        }
    };
    let now = state.clock.now_us();
    if let Err(err) = state
        .store
        .record_machine_seen(&machine_id, now, None, None, None)
    {
        return error_response(&store_err(err));
    }
    let policy = state.collection_policy(&machine_id);
    let inventory = match state.store.inventory(Some(&machine_id)) {
        Ok(items) => items,
        Err(err) => return error_response(&store_err(err)),
    };
    let mut origins = std::collections::HashSet::new();
    let incoming: Vec<_> = request
        .events
        .into_iter()
        .map(|mut row| {
            if row.origin_machine_id.as_deref() == Some(machine_id.as_str()) {
                origins.insert(row.event.event_id.clone());
            }
            if row.response_identity.is_some() {
                row.event.response_hash = row.response_identity;
            }
            row.event
        })
        .collect();
    if incoming.iter().any(|e| {
        e.response_hash
            .as_deref()
            .is_some_and(|h| !tokonomi_core::billing::valid_response_hash(h))
    }) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"invalid response_hash"})),
        )
            .into_response();
    }
    let allowed: Vec<UsageEvent> = incoming
        .into_iter()
        .filter(|e| {
            tokonomi_integrations::registry::builtin(e.tool).is_some()
                || inventory.iter().any(|(_, i)| {
                    i.id == e.tool
                        && i.capabilities
                            .contains(&tokonomi_core::inventory::Capability::Usage)
                })
        })
        .filter(|e| policy.allows_tool(e.tool) && policy.allows_project(e.project.as_deref()))
        .collect();
    match state
        .store
        .ingest_corrected(&machine_id, &allowed, &request.corrections, &origins)
        .map_err(store_err)
    {
        Ok(()) => {
            if !allowed.is_empty() {
                state.events.send(HubStreamEvent::usage_updated(
                    format_ts_us(now),
                    machine_id,
                    u64::try_from(allowed.len()).unwrap_or(u64::MAX),
                ));
            }
            policy_response(&policy)
        }
        Err(err) => error_response(&err),
    }
}

const TRACE_PARSER_VERSION: i64 = 1;

fn chunk_upload(machine_id: &str, headers: &HeaderMap, body: Bytes) -> Option<ChunkUpload> {
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|v| !v.is_empty())
    };
    let sha256 = header("x-tokonomi-sha256")?;
    let source_hash = header("x-tokonomi-source-hash")?;
    let is_hex64 = |v: &str| {
        v.len() == 64
            && v.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    };
    if !is_hex64(sha256) || !is_hex64(source_hash) {
        return None;
    }
    Some(ChunkUpload {
        machine_id: machine_id.to_owned(),
        tool: header("x-tokonomi-tool")?.parse().ok()?,
        session_id: header("x-tokonomi-session-id")?.to_owned(),
        source_hash: source_hash.to_owned(),
        seq: header("x-tokonomi-seq")?.parse().ok()?,
        sha256: sha256.to_owned(),
        parser_version: TRACE_PARSER_VERSION,
        compressed: body.to_vec(),
    })
}

pub(super) async fn trace_chunks_route(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let machine_id = match authenticated(&state, &headers) {
        Ok(id) => id,
        Err(response) => return response,
    };
    let now = state.clock.now_us();
    if let Err(err) = state
        .store
        .record_machine_seen(&machine_id, now, None, None, None)
    {
        return error_response(&store_err(err));
    }
    let policy = state.collection_policy(&machine_id);
    if !policy.traces {
        return policy_response(&policy);
    }
    let Some(upload) = chunk_upload(&machine_id, &headers, body) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "missing or malformed trace chunk headers" })),
        )
            .into_response();
    };
    if tokonomi_integrations::registry::trace_format(upload.tool).is_none() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"unsupported trace format"})),
        )
            .into_response();
    }
    if !policy.allows_tool(upload.tool) {
        return policy_response(&policy);
    }
    match state.store.put_trace_chunk(state.blobs.as_ref(), &upload) {
        Ok(outcome) if outcome.http_status() == 200 => {
            if let Some(title) = headers
                .get("x-tokonomi-trace-title")
                .and_then(|h| h.to_str().ok())
                .and_then(tokonomi_core::trace::TraceTitle::from_header)
                && let Err(err) = state.store.record_title(
                    &machine_id,
                    upload.tool,
                    &upload.source_hash,
                    upload.seq,
                    Some(&title),
                )
            {
                return error_response(&store_err(err));
            }
            policy_response(&policy)
        }
        Ok(outcome) => (
            StatusCode::from_u16(outcome.http_status()).unwrap_or(StatusCode::BAD_REQUEST),
            Json(json!({ "error": format!("{outcome:?}") })),
        )
            .into_response(),
        Err(err) => error_response(&store_err(err)),
    }
}
