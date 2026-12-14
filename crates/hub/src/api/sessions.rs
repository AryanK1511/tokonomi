use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent};
use tokonomi_core::pricing::{ConfiguredPrices, PricingConfig, price_events};
use tokonomi_hub_store::{SessionListFilter, SessionRollup};
use ts_rs::TS;

use super::{bad_request, format_ts_us, not_found};
use crate::{HubState, error_response, store_err};

#[derive(Deserialize)]
pub(crate) struct SessionsQuery {
    tool: Option<String>,
    machine_id: Option<String>,
    q: Option<String>,
}

#[derive(Serialize, TS)]
#[ts(rename = "SessionSummary")]
struct SessionSummaryDto {
    machine_id: String,
    machine_hostname: String,
    session_id: String,
    parent_session_id: Option<String>,
    tool: Tool,
    model: String,
    project: Option<String>,
    started_at: String,
    last_event_at: String,
    duration_ms: u64,
    tokens: TokenCounts,
    #[ts(type = "number | bigint")]
    total_tokens: u64,
    #[ts(type = "number | bigint")]
    cost_nanodollars: u64,
    event_count: u64,
    unpriced_events: u64,
    subagent_count: u64,
    has_traces: bool,
}

pub(super) fn dominant_model(events: &[UsageEvent]) -> String {
    let mut counts: BTreeMap<&str, u64> = BTreeMap::new();
    for ev in events {
        if !ev.model.is_empty() {
            let c = counts.entry(ev.model.as_str()).or_insert(0);
            *c = c.saturating_add(1);
        }
    }
    counts
        .into_iter()
        .max_by(|(m1, c1), (m2, c2)| c1.cmp(c2).then_with(|| m2.cmp(m1)))
        .map_or_else(|| "unknown".to_owned(), |(m, _)| m.to_owned())
}

pub(super) fn duration_ms(first_us: i64, last_us: i64) -> u64 {
    let diff = last_us.saturating_sub(first_us);
    u64::try_from(diff).unwrap_or(0) / 1_000
}

fn build_session_summary(
    rollup: &SessionRollup,
    hostname: String,
    events: &[UsageEvent],
    subagent_count: u64,
    has_traces: bool,
    catalog: &ConfiguredPrices,
) -> SessionSummaryDto {
    let pricing = price_events(events, catalog, &PricingConfig::default());
    SessionSummaryDto {
        machine_id: rollup.machine_id.clone(),
        machine_hostname: hostname,
        session_id: rollup.session_id.clone(),
        parent_session_id: rollup.parent_session_id.clone(),
        tool: rollup.tool,
        model: dominant_model(events),
        project: rollup.project.clone(),
        started_at: format_ts_us(rollup.first_event_us),
        last_event_at: format_ts_us(rollup.last_event_us),
        duration_ms: duration_ms(rollup.first_event_us, rollup.last_event_us),
        tokens: rollup.tokens,
        total_tokens: rollup.tokens.total(),
        cost_nanodollars: pricing.total_cost_nanodollars,
        unpriced_events: pricing.unpriced_events,
        event_count: rollup.event_count,
        subagent_count,
        has_traces,
    }
}

#[derive(Serialize, TS)]
#[ts(export, rename = "SessionsResponse")]
struct SessionsResponseDto {
    sessions: Vec<SessionSummaryDto>,
    total: usize,
}

pub(crate) async fn sessions_route(
    State(state): State<HubState>,
    Query(query): Query<SessionsQuery>,
) -> Response {
    let tool = match state.parse_tool(query.tool.as_deref()) {
        Ok(t) => t,
        Err(err) => return bad_request(err),
    };
    let machine_id = query
        .machine_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "all")
        .map(str::to_owned);

    let sessions = match state.store.list_sessions_filtered(&SessionListFilter {
        tool,
        machine_id: machine_id.clone(),
        q: query.q,
    }) {
        Ok(s) => s,
        Err(err) => return error_response(&store_err(err)),
    };

    let all_sessions = match state.store.list_sessions(machine_id.as_deref()) {
        Ok(s) => s,
        Err(err) => return error_response(&store_err(err)),
    };
    let mut child_counts: BTreeMap<(String, Tool, String), u64> = BTreeMap::new();
    for s in &all_sessions {
        if let Some(ref parent) = s.parent_session_id {
            let c = child_counts
                .entry((s.machine_id.clone(), s.tool, parent.clone()))
                .or_insert(0);
            *c = c.saturating_add(1);
        }
    }

    let traced = match state.store.sessions_with_traces() {
        Ok(t) => t,
        Err(err) => return error_response(&store_err(err)),
    };
    let hostnames: BTreeMap<String, String> = match state.store.list_machine_records() {
        Ok(recs) => recs
            .into_iter()
            .map(|r| (r.machine_id, r.hostname))
            .collect(),
        Err(err) => return error_response(&store_err(err)),
    };
    let events = match state.store.usage_events_for_sessions(&sessions) {
        Ok(evs) => evs,
        Err(err) => return error_response(&store_err(err)),
    };
    let mut events_by_session: BTreeMap<(String, Tool, String), Vec<UsageEvent>> = BTreeMap::new();
    for row in events {
        events_by_session
            .entry((row.machine_id, row.event.tool, row.event.session_id.clone()))
            .or_default()
            .push(row.event);
    }

    let catalog = state.configured_prices();
    let summaries: Vec<SessionSummaryDto> = sessions
        .iter()
        .map(|s| {
            let key = (s.machine_id.clone(), s.tool, s.session_id.clone());
            let host = hostnames
                .get(&s.machine_id)
                .cloned()
                .unwrap_or_else(|| s.machine_id.clone());
            let evs = events_by_session
                .get(&key)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let sub_count = child_counts.get(&key).copied().unwrap_or(0);
            let has_traces = traced.contains(&key);
            build_session_summary(s, host, evs, sub_count, has_traces, &catalog)
        })
        .collect();
    let total = summaries.len();
    (
        StatusCode::OK,
        Json(SessionsResponseDto {
            sessions: summaries,
            total,
        }),
    )
        .into_response()
}

#[derive(Deserialize)]
pub(crate) struct OptionalToolQuery {
    pub(super) tool: Option<String>,
}

#[derive(Serialize, TS)]
#[ts(rename = "SessionStep")]
struct SessionStepDto {
    provider: Option<String>,
    billing_account: Option<String>,
    priced: bool,
    estimated_using: Option<String>,
    event_id: String,
    timestamp: String,
    offset_ms: u64,
    duration_ms: u64,
    model: String,
    tool: Tool,
    session_id: String,
    is_subagent: bool,
    subagent_id: Option<String>,
    label: String,
    tokens: TokenCounts,
    #[ts(type = "number | bigint")]
    cost_nanodollars: u64,
}

#[derive(Serialize, TS)]
#[ts(rename = "SessionTreeNode")]
struct SessionTreeNodeDto {
    session_id: String,
    subagent_id: Option<String>,
    label: String,
    tool: Tool,
    model: String,
    is_subagent: bool,
    started_at: String,
    duration_ms: u64,
    tokens: TokenCounts,
    #[ts(type = "number | bigint")]
    cost_nanodollars: u64,
    event_count: u64,
    unpriced_events: u64,
    children: Vec<SessionTreeNodeDto>,
}

#[derive(Serialize, TS)]
#[ts(export, rename = "SessionDetailResponse")]
struct SessionDetailResponseDto {
    session: SessionSummaryDto,
    tree: SessionTreeNodeDto,
    steps: Vec<SessionStepDto>,
}

fn build_tree_node(
    node: &SessionRollup,
    children_map: &BTreeMap<String, Vec<&SessionRollup>>,
    events_by_session: &BTreeMap<String, Vec<UsageEvent>>,
    catalog: &ConfiguredPrices,
    visited: &mut BTreeSet<String>,
) -> SessionTreeNodeDto {
    let evs = events_by_session
        .get(&node.session_id)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let model = dominant_model(evs);
    let pricing = price_events(evs, catalog, &PricingConfig::default());
    let subagent_id = evs.iter().find_map(|e| e.subagent_id.clone());
    let label = if node.is_subagent {
        subagent_id
            .clone()
            .unwrap_or_else(|| node.session_id.clone())
    } else {
        format!("Root Session · {model}")
    };

    let mut children = Vec::new();
    if let Some(kids) = children_map.get(&node.session_id) {
        for kid in kids {
            if visited.insert(kid.session_id.clone()) {
                children.push(build_tree_node(
                    kid,
                    children_map,
                    events_by_session,
                    catalog,
                    visited,
                ));
            }
        }
    }

    SessionTreeNodeDto {
        session_id: node.session_id.clone(),
        subagent_id,
        label,
        tool: node.tool,
        model,
        is_subagent: node.is_subagent,
        started_at: format_ts_us(node.first_event_us),
        duration_ms: duration_ms(node.first_event_us, node.last_event_us),
        tokens: node.tokens,
        cost_nanodollars: pricing.total_cost_nanodollars,
        unpriced_events: pricing.unpriced_events,
        event_count: node.event_count,
        children,
    }
}

pub(crate) async fn session_detail_route(
    State(state): State<HubState>,
    UrlPath((machine_id, session_id)): UrlPath<(String, String)>,
    Query(query): Query<OptionalToolQuery>,
) -> Response {
    let tool = match state.parse_tool(query.tool.as_deref()) {
        Ok(t) => t,
        Err(err) => return bad_request(err),
    };
    let detail = match state
        .store
        .get_session_detail(&machine_id, &session_id, tool)
    {
        Ok(Some(d)) => d,
        Ok(None) => return not_found("session not found"),
        Err(err) => return error_response(&store_err(err)),
    };

    let hostname = match state.store.list_machine_records() {
        Ok(recs) => recs
            .into_iter()
            .find(|r| r.machine_id == machine_id)
            .map_or_else(|| machine_id.clone(), |r| r.hostname),
        Err(err) => return error_response(&store_err(err)),
    };

    let mut events_by_session: BTreeMap<String, Vec<UsageEvent>> = BTreeMap::new();
    for ev in &detail.steps {
        events_by_session
            .entry(ev.session_id.clone())
            .or_default()
            .push(ev.clone());
    }

    let mut children_map: BTreeMap<String, Vec<&SessionRollup>> = BTreeMap::new();
    for desc in &detail.descendants {
        if let Some(ref parent) = desc.parent_session_id {
            children_map.entry(parent.clone()).or_default().push(desc);
        }
    }

    let catalog = state.configured_prices();
    let root_events = events_by_session
        .get(&detail.session.session_id)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let subagent_count = u64::try_from(detail.descendants.len()).unwrap_or(u64::MAX);
    let session = build_session_summary(
        &detail.session,
        hostname,
        root_events,
        subagent_count,
        detail.has_traces,
        &catalog,
    );

    let mut visited = BTreeSet::new();
    visited.insert(detail.session.session_id.clone());
    let tree = build_tree_node(
        &detail.session,
        &children_map,
        &events_by_session,
        &catalog,
        &mut visited,
    );

    let start_us = detail.session.first_event_us;
    let empty_cfg = PricingConfig::default();
    let billing = state.with_document(|config| config.billing.clone());
    let mut steps = Vec::with_capacity(detail.steps.len());
    for (idx, ev) in detail.steps.iter().enumerate() {
        let ts_us = ev.timestamp.as_microsecond();
        let offset = duration_ms(start_us, ts_us);
        let step_dur = detail
            .steps
            .get(idx + 1)
            .map(|next| duration_ms(ts_us, next.timestamp.as_microsecond()).max(1_000))
            .unwrap_or(1_000);
        let pricing = price_events(std::slice::from_ref(ev), &catalog, &empty_cfg);
        let label = match ev.subagent_id.as_deref() {
            Some(sub) => format!("{} · {sub}", ev.model),
            None => format!("{} · turn {}", ev.model, idx + 1),
        };
        steps.push(SessionStepDto {
            event_id: ev.event_id.clone(),
            timestamp: format_ts_us(ts_us),
            offset_ms: offset,
            duration_ms: step_dur,
            model: ev.model.clone(),
            tool: ev.tool,
            session_id: ev.session_id.clone(),
            is_subagent: ev.is_subagent,
            subagent_id: ev.subagent_id.clone(),
            label,
            tokens: ev.tokens,
            provider: ev.provider.clone(),
            billing_account: billing.account_for(&machine_id, ev).map(str::to_owned),
            priced: pricing.unpriced_events == 0,
            estimated_using: pricing.auto_review_estimates.into_keys().next(),
            cost_nanodollars: pricing.total_cost_nanodollars,
        });
    }

    (
        StatusCode::OK,
        Json(SessionDetailResponseDto {
            session,
            tree,
            steps,
        }),
    )
        .into_response()
}
