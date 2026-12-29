use std::collections::{BTreeMap, BTreeSet};

use axum::extract::{Path as UrlPath, Query, RawQuery, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent};
use tokonomi_core::pricing::{ConfiguredPrices, grouped_prices, price_events};
use tokonomi_store::hub::{SEARCH_LIMIT_CAP, SearchFilter, SessionRollup};
use ts_rs::TS;

use super::{
    activity::Activity,
    bad_request, format_ts_us,
    groups::{SessionGroups, SessionKey},
    not_found, ratio_bps,
};
use crate::browser::CallerAccess;
use crate::{HubState, error_response, store_err};

#[derive(Serialize, TS)]
#[ts(rename = "SessionSummary")]
struct SessionSummaryDto {
    machine_id: String,
    machine_hostname: String,
    session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    title: Option<String>,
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
    matches: Vec<TranscriptMatchDto>,
    contributions: Vec<SessionContributionDto>,
    share_bps: u64,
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
    cost_nanodollars: u64,
    unpriced_events: u64,
) -> SessionSummaryDto {
    let first = events
        .first()
        .map_or(rollup.first_event_us, |e| e.timestamp.as_microsecond());
    let last = events
        .last()
        .map_or(rollup.last_event_us, |e| e.timestamp.as_microsecond());
    let tokens = events
        .iter()
        .fold(TokenCounts::default(), |n, e| n.saturating_add(&e.tokens));
    SessionSummaryDto {
        machine_id: rollup.machine_id.clone(),
        machine_hostname: hostname,
        session_id: rollup.session_id.clone(),
        title: None,
        parent_session_id: rollup.parent_session_id.clone(),
        tool: rollup.tool,
        model: dominant_model(events),
        project: rollup
            .project
            .clone()
            .or_else(|| events.iter().find_map(|e| e.project.clone())),
        started_at: format_ts_us(first),
        last_event_at: format_ts_us(last),
        duration_ms: duration_ms(first, last),
        tokens,
        total_tokens: tokens.total(),
        cost_nanodollars,
        unpriced_events,
        event_count: u64::try_from(events.len()).unwrap_or(u64::MAX),
        share_bps: 0,
        matches: vec![],
        contributions: vec![],
        subagent_count,
        has_traces,
    }
}

#[derive(Serialize, TS)]
#[ts(rename = "TranscriptMatch")]
struct TranscriptMatchDto {
    session_id: String,
    turn_index: usize,
    role: &'static str,
    snippet: String,
}

#[derive(Serialize, TS)]
#[ts(rename = "SessionContribution")]
struct SessionContributionDto {
    event_count: u64,
    unpriced_events: u64,
    session_id: String,
    parent_session_id: Option<String>,
    #[ts(type = "number | bigint")]
    total_tokens: u64,
    #[ts(type = "number | bigint")]
    cost_nanodollars: u64,
}

#[derive(Serialize, TS)]
#[ts(export, rename = "SessionsResponse")]
struct SessionsResponseDto {
    sessions: Vec<SessionSummaryDto>,
    total: usize,
    matches_truncated: bool,
}

#[derive(Default)]
struct Group {
    events: Vec<UsageEvent>,
    has_traces: bool,
    metadata_match: bool,
    matches: Vec<TranscriptMatchDto>,
}

fn collect_matches(
    state: &HubState,
    query: &str,
    window: &SearchFilter,
    keys: &BTreeSet<SessionKey>,
    index: &SessionGroups,
    groups: &mut BTreeMap<SessionKey, Group>,
) -> Result<bool, Response> {
    // Request one extra row so the UI only flags a limit when it was actually reached.
    const DISPLAY_LIMIT: usize = SEARCH_LIMIT_CAP - 1;
    let matches = state
        .store
        .search_scoped_turns(state.blobs.as_ref(), query, window, DISPLAY_LIMIT + 1, keys)
        .map_err(|e| error_response(&store_err(e)))?;
    let truncated = matches.len() > DISPLAY_LIMIT;
    for (hit, turn_index, _) in matches.into_iter().take(DISPLAY_LIMIT) {
        let key = index.root(&(hit.machine_id, hit.tool, hit.session_id.clone()));
        if let Some(group) = groups.get_mut(&key) {
            group.matches.push(TranscriptMatchDto {
                session_id: hit.session_id,
                turn_index,
                role: super::traces::doc_kind_to_role(hit.kind),
                snippet: hit.snippet,
            });
        }
    }
    Ok(truncated)
}

fn contributions(
    events: &[UsageEvent],
    catalog: &ConfiguredPrices,
    cost: u64,
) -> Vec<SessionContributionDto> {
    let mut members = BTreeMap::<&str, Vec<&UsageEvent>>::new();
    for event in events {
        members.entry(&event.session_id).or_default().push(event);
    }
    let prices = grouped_prices(
        members
            .iter()
            .map(|(key, rows)| (key, rows.iter().copied())),
        catalog,
        cost,
    );
    members
        .into_iter()
        .zip(prices.into_values())
        .map(|((session_id, events), price)| SessionContributionDto {
            event_count: u64::try_from(events.len()).unwrap_or(u64::MAX),
            unpriced_events: price.unpriced_events,
            session_id: session_id.to_owned(),
            parent_session_id: events.iter().find_map(|e| e.parent_session_id.clone()),
            total_tokens: events
                .iter()
                .map(|e| e.tokens.total())
                .fold(0, u64::saturating_add),
            cost_nanodollars: price.total_nanodollars,
        })
        .collect()
}

pub(crate) async fn sessions_route(
    State(state): State<HubState>,
    access: Option<Extension<CallerAccess>>,
    RawQuery(raw): RawQuery,
) -> Result<impl IntoResponse, Response> {
    let allow_traces = access.is_none_or(|Extension(a)| a.traces);
    run_sessions_query(&state, raw.as_deref(), allow_traces, false)
}

pub(crate) async fn trace_search_route(
    State(state): State<HubState>,
    RawQuery(raw): RawQuery,
) -> Result<impl IntoResponse, Response> {
    run_sessions_query(&state, raw.as_deref(), true, true)
}

fn run_sessions_query(
    state: &HubState,
    raw: Option<&str>,
    allow_traces: bool,
    traces_only: bool,
) -> Result<Json<SessionsResponseDto>, Response> {
    let (scope, mut rows) = Activity::load(state, raw, &["q", "measure", "bucket_start_us"])?;
    let measure = scope.get("measure");
    if !matches!(measure, None | Some("cost" | "tokens")) {
        return Err(bad_request("invalid measure"));
    }
    let query = scope.get("q").unwrap_or_default().trim().to_lowercase();
    if traces_only && query.is_empty() {
        return Err(bad_request("missing search query q"));
    }
    let catalog = state.configured_prices(&scope.config);
    let mut cost = price_events(rows.iter().map(|r| &r.event), &catalog).total_cost_nanodollars;
    let mut window = SearchFilter {
        since_us: scope.since_us,
        until_us: Some(scope.until_us),
        ..Default::default()
    };
    if let Some(raw_start) = scope.get("bucket_start_us") {
        let start = raw_start
            .parse::<i64>()
            .map_err(|_| bad_request("invalid bucket_start_us"))?;
        // Recreate the original chart's allocation rather than rounding the smaller set twice.
        let point = scope
            .series(&rows, &catalog, cost)?
            .into_iter()
            .find(|point| point.start_us == start)
            .ok_or_else(|| bad_request("unknown bucket_start_us"))?;
        cost = point.total_nanodollars;
        window.since_us = Some(start);
        window.until_us = Some(point.end_us);
        rows.retain(|row| (start..point.end_us).contains(&row.event.timestamp.as_microsecond()));
    }
    let total_tokens = rows
        .iter()
        .map(|r| r.event.tokens.total())
        .fold(0, u64::saturating_add);
    let index = SessionGroups::load(state)?;
    let mut titles = state
        .store
        .trace_titles()
        .map_err(|e| error_response(&store_err(e)))?;
    let traced = state
        .store
        .sessions_with_traces()
        .map_err(|e| error_response(&store_err(e)))?;
    let hostnames: BTreeMap<_, _> = state
        .store
        .list_machine_records()
        .map_err(|e| error_response(&store_err(e)))?
        .into_iter()
        .map(|r| (r.machine_id, r.hostname))
        .collect();
    let mut keys = BTreeSet::new();
    let mut groups = BTreeMap::<SessionKey, Group>::new();
    for row in rows {
        let event = row.event;
        let key = (row.machine_id, event.tool, event.session_id.clone());
        let root = index.root(&key);
        let group = groups.entry(root.clone()).or_default();
        group.has_traces |= traced.contains(&key) || traced.contains(&root);
        if !query.is_empty() {
            if !traces_only {
                let contains = |s: &str| s.to_lowercase().contains(&query);
                group.metadata_match |= contains(&root.2)
                    || matches_title(&titles, &root, &key, &query)
                    || contains(&event.session_id)
                    || contains(&event.model)
                    || event.project.as_deref().is_some_and(contains)
                    || index
                        .sessions
                        .get(&root)
                        .and_then(|s| s.project.as_deref())
                        .is_some_and(contains);
            }
            if allow_traces {
                keys.insert(key);
            }
        }
        group.events.push(event);
    }
    let matches_truncated = !query.is_empty()
        && allow_traces
        && collect_matches(state, &query, &window, &keys, &index, &mut groups)?;
    let prices = grouped_prices(
        groups.iter().map(|(key, g)| (key, g.events.as_slice())),
        &catalog,
        cost,
    );
    let mut sessions = Vec::new();
    for ((key, group), price) in groups.into_iter().zip(prices.into_values()) {
        if traces_only && group.matches.is_empty() {
            continue;
        }
        if !traces_only && !query.is_empty() && !group.metadata_match && group.matches.is_empty() {
            continue;
        }
        let Some(rollup) = index.sessions.get(&key) else {
            continue;
        };
        let hostname = hostnames.get(&key.0).unwrap_or(&key.0).clone();
        let events = &group.events;
        let members = if events.iter().any(|e| e.session_id != key.2) {
            contributions(events, &catalog, price.total_nanodollars)
        } else {
            Vec::new()
        };
        let subagents = members.iter().filter(|m| m.session_id != key.2).count();
        let mut summary = build_session_summary(
            rollup,
            hostname,
            events,
            u64::try_from(subagents).unwrap_or(u64::MAX),
            group.has_traces,
            price.total_nanodollars,
            price.unpriced_events,
        );
        summary.title = titles.remove(&key);
        summary.parent_session_id = None;
        summary.matches = group.matches;
        summary.contributions = members;
        summary.share_bps = match measure {
            Some("cost") => ratio_bps(summary.cost_nanodollars, cost),
            _ => ratio_bps(summary.total_tokens, total_tokens),
        };
        sessions.push(summary);
    }
    sessions.sort_by(|a, b| {
        let rank = match measure {
            Some("tokens") => b.total_tokens.cmp(&a.total_tokens),
            Some("cost") => b.cost_nanodollars.cmp(&a.cost_nanodollars),
            _ => b.last_event_at.cmp(&a.last_event_at),
        };
        rank.then_with(|| {
            (&a.machine_id, a.tool, &a.session_id).cmp(&(&b.machine_id, b.tool, &b.session_id))
        })
    });
    Ok(Json(SessionsResponseDto {
        total: sessions.len(),
        sessions,
        matches_truncated,
    }))
}

#[derive(Deserialize)]
pub(crate) struct OptionalToolQuery {
    pub(super) tool: Option<String>,
}

#[derive(Serialize, TS)]
#[ts(rename = "SessionStep")]
struct SessionStepDto {
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    credited_machine_id: Option<String>,
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    credited_session_id: Option<String>,
    provider: Option<String>,
    actual_spend_nanodollars: Option<String>,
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
    let pricing = price_events(evs, catalog);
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

    let config = state.with_document(Clone::clone);
    let catalog = state.configured_prices(&config);
    let root_events = events_by_session
        .get(&detail.session.session_id)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let subagent_count = u64::try_from(detail.descendants.len()).unwrap_or(u64::MAX);
    let price = price_events(root_events, &catalog);
    let mut session = build_session_summary(
        &detail.session,
        hostname,
        root_events,
        subagent_count,
        detail.has_traces,
        price.total_cost_nanodollars,
        price.unpriced_events,
    );

    session.title =
        match state
            .store
            .session_title(&session.machine_id, session.tool, &session.session_id)
        {
            Ok(title) => title,
            Err(err) => return error_response(&store_err(err)),
        };
    let mut visited = BTreeSet::new();
    visited.insert(detail.session.session_id.clone());
    let tree = build_tree_node(
        &detail.session,
        &children_map,
        &events_by_session,
        &catalog,
        &mut visited,
    );

    let credits = match state.store.credits(false) {
        Ok(c) => c,
        Err(err) => return error_response(&store_err(err)),
    };
    let start_us = detail.session.first_event_us;
    let mut steps = Vec::with_capacity(detail.steps.len());
    for (idx, ev) in detail.steps.iter().enumerate() {
        let ts_us = ev.timestamp.as_microsecond();
        let offset = duration_ms(start_us, ts_us);
        let step_dur = detail
            .steps
            .get(idx + 1)
            .map(|next| duration_ms(ts_us, next.timestamp.as_microsecond()).max(1_000))
            .unwrap_or(1_000);
        let pricing = price_events(std::slice::from_ref(ev), &catalog);
        let label = match ev.subagent_id.as_deref() {
            Some(sub) => format!("{} · {sub}", ev.model),
            None => format!("{} · turn {}", ev.model, idx + 1),
        };
        let owner = credits.owner(&machine_id, ev);
        steps.push(SessionStepDto {
            credited_machine_id: owner.map(|o| o.0.clone()),
            credited_session_id: owner.map(|o| o.1.clone()),
            actual_spend_nanodollars: ev.actual_spend_nanodollars.map(|n| n.to_string()),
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

fn matches_title(
    titles: &BTreeMap<SessionKey, String>,
    root: &SessionKey,
    key: &SessionKey,
    query: &str,
) -> bool {
    let matches = |k| {
        titles
            .get(k)
            .is_some_and(|t| t.to_lowercase().contains(query))
    };
    matches(root) || (key != root && matches(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Covers: R-DRILL-4
    #[test]
    fn child_title_matches_within_its_session_group() {
        let key = |id: &str| ("machine".to_owned(), Tool::Codex, id.to_owned());
        let root = key("parent");
        let child = key("worker");
        let titles = BTreeMap::from([
            (root.clone(), "Parent task".to_owned()),
            (child.clone(), "Review Billing".to_owned()),
        ]);
        assert!(matches_title(&titles, &root, &child, "parent"));
        assert!(matches_title(&titles, &root, &child, "bill"));
        assert!(!matches_title(&titles, &root, &key("other"), "bill"));
    }
}
