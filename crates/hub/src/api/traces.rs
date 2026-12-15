use std::collections::BTreeMap;
use std::time::Instant;

use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use tokonomi_core::model::Tool;
use tokonomi_store::hub::{
    SEARCH_LIMIT_CAP, SearchFilter, SessionRollup, TraceDeletion, TranscriptTurnKind,
};
use ts_rs::TS;

use super::sessions::OptionalToolQuery;
use super::{DAY_US, bad_request, format_ts_us, not_found};
use crate::{HubState, error_response, store_err};

#[derive(Deserialize)]
pub(crate) struct TraceSearchQuery {
    q: Option<String>,
    tool: Option<String>,
    machine_id: Option<String>,
    project: Option<String>,
    session_id: Option<String>,
    since_us: Option<i64>,
    until_us: Option<i64>,
    limit: Option<usize>,
}

pub(super) fn doc_kind_to_role(kind: tokonomi_core::trace::TraceDocKind) -> &'static str {
    match kind {
        tokonomi_core::trace::TraceDocKind::Prompt => "user",
        tokonomi_core::trace::TraceDocKind::Reply => "assistant",
        tokonomi_core::trace::TraceDocKind::ToolCall => "tool_call",
        tokonomi_core::trace::TraceDocKind::ToolOutput => "tool_result",
    }
}

fn turn_kind_to_role(kind: TranscriptTurnKind) -> &'static str {
    match kind {
        TranscriptTurnKind::Prompt => "user",
        TranscriptTurnKind::Reply => "assistant",
        TranscriptTurnKind::Thinking => "thinking",
        TranscriptTurnKind::ToolCall => "tool_call",
        TranscriptTurnKind::ToolOutput => "tool_result",
    }
}

#[derive(Serialize, TS)]
#[ts(rename = "TraceSearchHit")]
struct TraceSearchHitDto {
    hit_id: String,
    machine_id: String,
    machine_hostname: String,
    session_id: String,
    tool: Tool,
    project: Option<String>,
    model: String,
    source_hash: String,
    seq: u64,
    timestamp: Option<String>,
    turn_index: usize,
    #[ts(type = r#""user" | "assistant" | "tool_call" | "tool_result" | "thinking""#)]
    role: &'static str,
    snippet: String,
    #[ts(type = "number | bigint")]
    token_count: u64,
}

#[derive(Serialize, TS)]
#[ts(export, rename = "TraceSearchResponse")]
struct TraceSearchResponseDto {
    query: String,
    total_hits: usize,
    elapsed_ms: u64,
    hits: Vec<TraceSearchHitDto>,
}

#[derive(Serialize, TS)]
#[ts(export, rename = "DeleteTracesResponse")]
struct DeleteTracesResponseDto {
    deleted_chunks: u64,
    deleted_sessions: u64,
    usage_events_preserved: bool,
}

pub(crate) async fn trace_search_route(
    State(state): State<HubState>,
    Query(query): Query<TraceSearchQuery>,
) -> Response {
    let started = Instant::now();
    let tool = match state.parse_tool(query.tool.as_deref()) {
        Ok(t) => t,
        Err(err) => return bad_request(err),
    };
    let clean = |v: Option<String>| {
        v.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "all")
            .map(str::to_owned)
    };
    let filter = SearchFilter {
        machine_id: clean(query.machine_id),
        tool,
        project: clean(query.project),
        session_id: clean(query.session_id),
        since_us: query.since_us,
        until_us: query.until_us,
    };
    let q_text = query.q.unwrap_or_default();
    let limit = query
        .limit
        .unwrap_or(SEARCH_LIMIT_CAP)
        .min(SEARCH_LIMIT_CAP);

    let hits =
        match state
            .store
            .search_transcript_turns(state.blobs.as_ref(), &q_text, &filter, limit)
        {
            Ok(h) => h,
            Err(err) => return error_response(&store_err(err)),
        };
    let hostnames: BTreeMap<String, String> = match state.store.list_machine_records() {
        Ok(recs) => recs
            .into_iter()
            .map(|r| (r.machine_id, r.hostname))
            .collect(),
        Err(err) => return error_response(&store_err(err)),
    };
    let sessions_map: BTreeMap<(String, Tool, String), SessionRollup> =
        match state.store.list_sessions(None) {
            Ok(list) => list
                .into_iter()
                .map(|s| ((s.machine_id.clone(), s.tool, s.session_id.clone()), s))
                .collect(),
            Err(err) => return error_response(&store_err(err)),
        };

    let dto_hits: Vec<TraceSearchHitDto> = hits
        .into_iter()
        .map(|(hit, turn_index, model)| {
            let host = hostnames
                .get(&hit.machine_id)
                .cloned()
                .unwrap_or_else(|| hit.machine_id.clone());
            let sess =
                sessions_map.get(&(hit.machine_id.clone(), hit.tool, hit.session_id.clone()));
            let project = sess.and_then(|s| s.project.clone());
            let ts = hit
                .timestamp_us
                .or_else(|| sess.map(|s| s.first_event_us))
                .map(format_ts_us);
            TraceSearchHitDto {
                hit_id: format!(
                    "{}::{}::{}::{}::{}",
                    hit.machine_id,
                    hit.tool.as_str(),
                    hit.source_hash,
                    hit.seq,
                    hit.doc_ordinal
                ),
                machine_id: hit.machine_id,
                machine_hostname: host,
                session_id: hit.session_id,
                tool: hit.tool,
                project,
                model: model.unwrap_or_default(),
                source_hash: hit.source_hash,
                seq: hit.seq,
                timestamp: ts,
                turn_index,
                role: doc_kind_to_role(hit.kind),
                snippet: hit.snippet,
                token_count: sess.map_or(0, |s| s.tokens.total()),
            }
        })
        .collect();

    let total_hits = dto_hits.len();
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    (
        StatusCode::OK,
        Json(TraceSearchResponseDto {
            query: q_text,
            total_hits,
            elapsed_ms,
            hits: dto_hits,
        }),
    )
        .into_response()
}

#[derive(Serialize, TS)]
#[ts(rename = "TraceTurn")]
struct TraceTurnDto {
    turn_index: usize,
    timestamp: Option<String>,
    #[ts(type = r#""user" | "assistant" | "tool_call" | "tool_result" | "thinking""#)]
    role: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    tool_name: Option<String>,
    content: String,
}

#[derive(Serialize, TS)]
#[ts(export, rename = "TraceSessionResponse")]
struct TraceSessionResponseDto {
    machine_id: String,
    machine_hostname: String,
    session_id: String,
    tool: Tool,
    project: Option<String>,
    started_at: Option<String>,
    turn_count: usize,
    skipped_chunks: u64,
    turns: Vec<TraceTurnDto>,
}

pub(crate) async fn trace_session_route(
    State(state): State<HubState>,
    UrlPath((machine_id, session_id)): UrlPath<(String, String)>,
    Query(query): Query<OptionalToolQuery>,
) -> Response {
    let tool = match state.parse_tool(query.tool.as_deref()) {
        Ok(t) => t,
        Err(err) => return bad_request(err),
    };
    let transcript = match state.store.read_session_transcript(
        state.blobs.as_ref(),
        &machine_id,
        &session_id,
        tool,
    ) {
        Ok(Some(t)) => t,
        Ok(None) => return not_found("trace transcript not found"),
        Err(err) => return error_response(&store_err(err)),
    };

    let hostname = match state.store.list_machine_records() {
        Ok(recs) => recs
            .into_iter()
            .find(|r| r.machine_id == machine_id)
            .map_or_else(|| machine_id.clone(), |r| r.hostname),
        Err(err) => return error_response(&store_err(err)),
    };
    let session_meta = state
        .store
        .get_session_detail(&machine_id, &session_id, Some(transcript.tool))
        .ok()
        .flatten();
    let project = session_meta
        .as_ref()
        .and_then(|d| d.session.project.clone());
    let started_at = session_meta
        .as_ref()
        .map(|d| format_ts_us(d.session.first_event_us))
        .or_else(|| {
            transcript
                .turns
                .iter()
                .find_map(|t| t.timestamp_us)
                .map(format_ts_us)
        });

    let turns: Vec<TraceTurnDto> = transcript
        .turns
        .into_iter()
        .map(|t| TraceTurnDto {
            turn_index: t.turn_index,
            timestamp: t.timestamp_us.map(format_ts_us),
            role: turn_kind_to_role(t.kind),
            model: t.model,
            tool_name: t.tool_name,
            content: t.content,
        })
        .collect();
    let turn_count = turns.len();

    (
        StatusCode::OK,
        Json(TraceSessionResponseDto {
            machine_id: transcript.machine_id,
            machine_hostname: hostname,
            session_id: transcript.session_id,
            tool: transcript.tool,
            project,
            started_at,
            turn_count,
            skipped_chunks: transcript.skipped_chunks,
            turns,
        }),
    )
        .into_response()
}

#[derive(Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export, optional_fields)]
struct DeleteTracesRequest {
    machine_id: Option<String>,
    project: Option<String>,
    session_id: Option<String>,
    tool: Option<String>,
    older_than_days: Option<u64>,
}

pub(crate) async fn delete_traces_route(
    State(state): State<HubState>,
    body: axum::body::Bytes,
) -> Response {
    let req: DeleteTracesRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(err) => return bad_request(err.to_string()),
    };

    let clean = |v: Option<String>| v.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
    let machine_id = clean(req.machine_id);
    let project = clean(req.project);
    let session_id = clean(req.session_id);
    let tool = match state.parse_tool(req.tool.as_deref()) {
        Ok(t) => t,
        Err(err) => return bad_request(err),
    };

    let has_session = session_id.is_some();
    let has_machine_only = machine_id.is_some() && !has_session;
    let has_project = project.is_some();
    let has_older = req.older_than_days.is_some();

    let mode_count = usize::from(has_session)
        + usize::from(has_machine_only)
        + usize::from(has_project)
        + usize::from(has_older);
    if mode_count != 1 {
        return bad_request(
            "specify exactly one deletion target: (machine_id + session_id), machine_id, project, or older_than_days",
        );
    }

    let target = if let Some(sid) = session_id {
        let Some(mid) = machine_id else {
            return bad_request("session_id deletion requires machine_id");
        };
        match tool {
            Some(t) => TraceDeletion::Session {
                machine_id: mid,
                tool: t,
                session_id: sid,
            },
            None => TraceDeletion::SessionAnyTool {
                machine_id: mid,
                session_id: sid,
            },
        }
    } else if let Some(proj) = project {
        if tool.is_some() {
            return bad_request("tool cannot be combined with project deletion");
        }
        TraceDeletion::Project { project: proj }
    } else if let Some(mid) = machine_id {
        if tool.is_some() {
            return bad_request(
                "tool cannot be combined with machine_id deletion without session_id",
            );
        }
        TraceDeletion::Machine { machine_id: mid }
    } else if let Some(days) = req.older_than_days {
        if days == 0 || tool.is_some() {
            return bad_request("older_than_days must be >= 1 and cannot be combined with tool");
        }
        let now_us = state.clock.now_us();
        let days_i64 = i64::try_from(days).unwrap_or(i64::MAX);
        let before_us = now_us.saturating_sub(days_i64.saturating_mul(DAY_US));
        TraceDeletion::OlderThan { before_us }
    } else {
        return bad_request("missing deletion target");
    };

    match state.delete_traces(&target) {
        Ok(report) => (
            StatusCode::OK,
            Json(DeleteTracesResponseDto {
                deleted_chunks: report.chunks_deleted,
                deleted_sessions: report.sessions_deleted,
                usage_events_preserved: true,
            }),
        )
            .into_response(),
        Err(err) => error_response(&err),
    }
}
