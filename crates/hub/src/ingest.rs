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
    Json(json!({"collection_policy":state.collection_policy(&machine_id),"capabilities":{"session_titles":true,"plan_usage":true}})).into_response()
}

#[derive(Deserialize)]
struct IngestRequest {
    #[serde(default)]
    plans: Vec<tokonomi_store::PlanUsage>,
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

fn valid_plan(row: &tokonomi_store::PlanUsage, now: i64) -> bool {
    let Ok(tool) = row.tool.parse::<tokonomi_core::model::Tool>() else {
        return false;
    };
    matches!(
        tool,
        tokonomi_core::model::Tool::ClaudeCode | tokonomi_core::model::Tool::Codex
    ) && (1..=99).contains(&row.profile)
        && row.observed <= now.saturating_add(60)
        && tokonomi_store::PlanUsage::new(tool, row.minutes, row.observed, row.resets, row.used_bps)
            .is_some()
}

// Plan readings cover the whole account and must travel in a separate batch.
fn check_plan_batch(
    rows: &[tokonomi_store::PlanUsage],
    events: usize,
    corrections: usize,
    now_us: i64,
    policy: &CollectionPolicy,
) -> Result<bool, ()> {
    if events != 0
        || corrections != 0
        || rows.len() > 100
        || rows.iter().any(|s| !valid_plan(s, now_us / 1_000_000))
    {
        return Err(());
    }
    Ok(policy.exclude_projects.is_empty()
        && rows
            .iter()
            .all(|s| s.tool.parse().is_ok_and(|tool| policy.allows_tool(tool))))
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
    if !request.plans.is_empty() {
        match check_plan_batch(
            &request.plans,
            request.events.len(),
            request.corrections.len(),
            now,
            &policy,
        ) {
            Err(()) => return (StatusCode::BAD_REQUEST, "invalid plan batch").into_response(),
            Ok(false) => return policy_response(&policy),
            Ok(true) => {}
        }
        if let Err(e) = state.store.ingest_plans(&request.plans) {
            return error_response(&store_err(e));
        }
        return Json(json!({"collection_policy":policy,"plans_saved":request.plans.len()}))
            .into_response();
    }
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

fn is_hex64(v: &str) -> bool {
    v.len() == 64
        && v.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

pub(super) async fn title_route(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    use tokonomi_core::trace::{TitleUpdate, TraceTitle};
    use tokonomi_store::TitleResult;
    let machine = match authenticated(&state, &headers) {
        Ok(id) => id,
        Err(response) => return response,
    };
    let policy = state.collection_policy(&machine);
    let Ok(update) = serde_json::from_slice::<TitleUpdate>(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if !policy.traces || !policy.allows_tool(update.tool) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"collection_policy":policy})),
        )
            .into_response();
    }
    if update.seq < 0
        || update.revision <= 0
        || update.session_id.trim().is_empty()
        || !is_hex64(&update.source_hash)
        || !is_hex64(&update.sha256)
        || tokonomi_integrations::registry::trace_format(update.tool).is_none()
        || update
            .title
            .as_ref()
            .is_some_and(|t| TraceTitle::new(t, update.custom).as_ref().map(|v| &v.text) != Some(t))
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    match state.store.apply_title(&machine, &update) {
        Ok(TitleResult::Applied) => {
            Json(json!({"acknowledged_revision":update.revision,"collection_policy":policy}))
                .into_response()
        }
        Ok(TitleResult::Missing) => {
            Json(json!({"missing_chunk":true,"collection_policy":policy})).into_response()
        }
        Ok(TitleResult::Conflict) => StatusCode::CONFLICT.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

#[cfg(test)]
mod plan_tests {
    use super::{CollectionPolicy, check_plan_batch, valid_plan};
    #[test]
    fn isolates_plan_uploads_and_applies_account_policy() -> Result<(), Box<dyn std::error::Error>>
    {
        use tokonomi_core::model::Tool;
        let mut row =
            tokonomi_store::PlanUsage::new(Tool::Codex, 300, 100, 120, 45).ok_or("sample")?;
        row.profile = 7;
        let mut policy = CollectionPolicy {
            tools: vec![Tool::Codex],
            ..Default::default()
        };
        let check = |n, events, corrections, t, policy: &CollectionPolicy| {
            check_plan_batch(&vec![row.clone(); n], events, corrections, t, policy)
        };
        let now = 100_000_000;
        for n in [1, 100] {
            assert_eq!(check(n, 0, 0, now, &policy), Ok(true));
        }
        for (n, e, c, t) in [
            (101, 0, 0, now),
            (1, 1, 0, now),
            (1, 0, 1, now),
            (1, 0, 0, 1_000_000),
        ] {
            assert!(check(n, e, c, t, &policy).is_err());
        }
        policy.exclude_projects.push("private".into());
        assert_eq!(check(1, 0, 0, now, &policy), Ok(false));
        policy.exclude_projects.clear();
        policy.tools = vec![Tool::ClaudeCode];
        assert_eq!(check(1, 0, 0, now, &policy), Ok(false));
        Ok(())
    }
    #[test]
    fn untrusted_plan_fields_are_checked() -> Result<(), Box<dyn std::error::Error>> {
        let mut sample = tokonomi_store::PlanUsage::new(
            tokonomi_core::model::Tool::ClaudeCode,
            300,
            100,
            200,
            0,
        )
        .ok_or("missing")?;
        assert!(!valid_plan(&sample, 100));
        sample.profile = 1;
        assert!(valid_plan(&sample, 100));
        assert!(!valid_plan(&sample, 1));
        sample.used_bps = 10001;
        assert!(!valid_plan(&sample, 100));
        sample.used_bps = 0;
        sample.tool = "unregistered".into();
        assert!(!valid_plan(&sample, 100));
        Ok(())
    }
}
