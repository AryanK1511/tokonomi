use std::collections::{BTreeMap, BTreeSet};
use std::str::FromStr;
use std::time::Instant;

use axum::Json;
use axum::body::Body;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_NONE_MATCH};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokonomi_core::config::{Subscription, provider_for_tool, resolve_plan_prices};
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent};
use tokonomi_core::pricing::{PriceCatalog, PricingConfig, compute_roi_bps, price_events};
use tokonomi_hub_store::{
    HubUsageEvent, MachineRecord, SEARCH_LIMIT_CAP, SearchFilter, SessionListFilter, SessionRollup,
    SubagentFilter, TraceDeletion, TranscriptTurnKind, UsageQueryFilter,
};
use tokonomi_web_assets::{AssetLookup, EmbeddedAssets, resolve_asset};

use crate::{HubState, error_response, store_err};

const ALL_TOOLS: [Tool; 3] = [Tool::ClaudeCode, Tool::Codex, Tool::Antigravity];
const DAY_US: i64 = 86_400_000_000;
const ONLINE_WINDOW_US: i64 = 600_000_000;

pub(crate) fn format_ts_us(us: i64) -> String {
    Timestamp::from_microsecond(us)
        .unwrap_or(Timestamp::UNIX_EPOCH)
        .to_string()
}

pub(crate) fn is_project_excluded(project: Option<&str>, patterns: &[String]) -> bool {
    let Some(raw_project) = project.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let proj_norm = normalize_project_path(raw_project);
    for raw_pattern in patterns {
        let trimmed = raw_pattern.trim();
        if trimmed.is_empty() {
            continue;
        }
        let stripped = trimmed.strip_suffix("/*").unwrap_or(trimmed);
        let pat_norm = normalize_project_path(stripped);
        if pat_norm.is_empty() {
            continue;
        }
        if pat_norm == "/" {
            if proj_norm.starts_with('/') {
                return true;
            }
            continue;
        }
        if proj_norm
            .strip_prefix(&pat_norm)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        {
            return true;
        }
    }
    false
}

fn normalize_project_path(path: &str) -> String {
    let lower = path.to_ascii_lowercase();
    let trimmed = lower.trim_end_matches('/');
    if trimmed.is_empty() && lower.starts_with('/') {
        "/".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn bad_request(message: impl Into<String>) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": message.into() })),
    )
        .into_response()
}

fn not_found(message: impl Into<String>) -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(json!({ "error": message.into() })),
    )
        .into_response()
}

fn parse_range(raw: Option<&str>, now_us: i64) -> Result<(&'static str, Option<i64>), String> {
    match raw.unwrap_or("30d") {
        "24h" => Ok(("24h", Some(now_us.saturating_sub(DAY_US)))),
        "7d" => Ok(("7d", Some(now_us.saturating_sub(7 * DAY_US)))),
        "30d" => Ok(("30d", Some(now_us.saturating_sub(30 * DAY_US)))),
        "90d" => Ok(("90d", Some(now_us.saturating_sub(90 * DAY_US)))),
        "all" => Ok(("all", None)),
        other => Err(format!(
            "invalid range `{other}`; expected one of 24h, 7d, 30d, 90d, all"
        )),
    }
}

fn parse_optional_tool(raw: Option<&str>) -> Result<Option<Tool>, String> {
    match raw.map(str::trim).filter(|s| !s.is_empty() && *s != "all") {
        None => Ok(None),
        Some(s) => Tool::from_str(s)
            .map(Some)
            .map_err(|_| format!("unknown tool `{s}`")),
    }
}

fn parse_subagent_filter(raw: Option<&str>) -> Result<SubagentFilter, String> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("all") => Ok(SubagentFilter::All),
        Some("only" | "true") => Ok(SubagentFilter::Only),
        Some("exclude" | "false") => Ok(SubagentFilter::Exclude),
        Some(other) => Err(format!(
            "invalid subagents filter `{other}`; expected all, only, or exclude"
        )),
    }
}

fn ratio_bps(numerator: u64, denominator: u64) -> u64 {
    if denominator == 0 {
        return 0;
    }
    let val = u128::from(numerator).saturating_mul(10_000) / u128::from(denominator);
    u64::try_from(val).unwrap_or(u64::MAX)
}

fn short_project_label(project: Option<&str>) -> String {
    let Some(raw) = project.map(str::trim).filter(|s| !s.is_empty()) else {
        return "unattributed".to_owned();
    };
    let cleaned = raw.trim_end_matches('/');
    let parts: Vec<&str> = cleaned.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() >= 2 {
        format!("{}/{}", parts[parts.len() - 2], parts[parts.len() - 1])
    } else {
        cleaned.to_owned()
    }
}

fn tool_display_label(tool: Tool) -> &'static str {
    match tool {
        Tool::ClaudeCode => "Claude Code",
        Tool::Codex => "OpenAI Codex",
        Tool::Antigravity => "Antigravity",
    }
}

fn plan_display_for_tool(
    subscriptions: &[Subscription],
    tool: Tool,
) -> (Option<String>, Option<String>) {
    let provider = provider_for_tool(tool);
    let matching: Vec<&Subscription> = subscriptions
        .iter()
        .filter(|s| s.provider == provider)
        .collect();
    if matching.is_empty() {
        return (None, None);
    }
    let ids = matching
        .iter()
        .map(|s| s.plan.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let labels = matching
        .iter()
        .map(|s| format!("{}/{}", s.provider, s.plan))
        .collect::<Vec<_>>()
        .join(" + ");
    (Some(ids), Some(labels))
}

fn machine_status(record: &MachineRecord, now_us: i64) -> &'static str {
    if record.revoked_at_us.is_some() {
        "revoked"
    } else if record
        .last_seen_at_us
        .is_some_and(|seen| now_us.saturating_sub(seen) <= ONLINE_WINDOW_US)
    {
        "online"
    } else {
        "offline"
    }
}

#[derive(Clone, Debug, Serialize)]
struct MachineSummaryDto {
    machine_id: String,
    hostname: String,
    os: Option<String>,
    arch: Option<String>,
    agent_version: Option<String>,
    status: &'static str,
    is_local: bool,
    last_seen_at: Option<String>,
    created_at: String,
    revoked_at: Option<String>,
    event_count_24h: u64,
    cost_nanodollars_30d: u64,
    active_tools: Vec<Tool>,
}

fn build_machine_summaries(
    state: &HubState,
    now_us: i64,
    catalog: &PriceCatalog,
) -> Result<Vec<MachineSummaryDto>, Response> {
    let records = state
        .store
        .list_machine_records()
        .map_err(|e| error_response(&store_err(e)))?;
    let events_30d = state
        .store
        .query_usage_events(&UsageQueryFilter {
            since_us: Some(now_us.saturating_sub(30 * DAY_US)),
            ..UsageQueryFilter::default()
        })
        .map_err(|e| error_response(&store_err(e)))?;
    let cutoff_24h = now_us.saturating_sub(DAY_US);

    let mut by_machine: BTreeMap<String, Vec<UsageEvent>> = BTreeMap::new();
    let mut count_24h: BTreeMap<String, u64> = BTreeMap::new();
    let mut tools_by_machine: BTreeMap<String, BTreeSet<Tool>> = BTreeMap::new();

    for row in events_30d {
        if row.event.timestamp.as_microsecond() >= cutoff_24h {
            let c = count_24h.entry(row.machine_id.clone()).or_insert(0);
            *c = c.saturating_add(1);
        }
        tools_by_machine
            .entry(row.machine_id.clone())
            .or_default()
            .insert(row.event.tool);
        by_machine
            .entry(row.machine_id)
            .or_default()
            .push(row.event);
    }

    let empty_cfg = PricingConfig::default();
    let mut out = Vec::with_capacity(records.len());
    for rec in records {
        let status = machine_status(&rec, now_us);
        let cost_30d = by_machine
            .get(&rec.machine_id)
            .map(|evs| price_events(evs, catalog, &empty_cfg).total_cost_nanodollars)
            .unwrap_or(0);
        let active_tools: Vec<Tool> = tools_by_machine
            .get(&rec.machine_id)
            .map(|set| set.iter().copied().collect())
            .unwrap_or_default();
        out.push(MachineSummaryDto {
            is_local: state.local_machine_id.as_deref() == Some(rec.machine_id.as_str()),
            event_count_24h: count_24h.get(&rec.machine_id).copied().unwrap_or(0),
            cost_nanodollars_30d: cost_30d,
            active_tools,
            last_seen_at: rec.last_seen_at_us.map(format_ts_us),
            created_at: format_ts_us(rec.created_at_us),
            revoked_at: rec.revoked_at_us.map(format_ts_us),
            machine_id: rec.machine_id,
            hostname: rec.hostname,
            os: rec.os,
            arch: rec.arch,
            agent_version: rec.agent_version,
            status,
        });
    }
    Ok(out)
}

pub(crate) async fn machines_route(State(state): State<HubState>) -> Response {
    let now_us = state.clock.now_us();
    let catalog = state.price_catalog();
    match build_machine_summaries(&state, now_us, &catalog) {
        Ok(machines) => (StatusCode::OK, Json(json!({ "machines": machines }))).into_response(),
        Err(resp) => resp,
    }
}

#[derive(Deserialize)]
pub(crate) struct OverviewQuery {
    range: Option<String>,
}

#[derive(Serialize)]
struct ToolRoiSummaryDto {
    tool: Tool,
    plan_id: Option<String>,
    plan_label: Option<String>,
    plan_price_nanodollars: Option<u64>,
    api_cost_nanodollars: u64,
    roi_bps: Option<u64>,
    tokens: TokenCounts,
    event_count: u64,
    session_count: u64,
}

#[derive(Serialize)]
struct BurnPointDto {
    bucket: String,
    claude_code_nanodollars: u64,
    codex_nanodollars: u64,
    antigravity_nanodollars: u64,
    total_nanodollars: u64,
    total_tokens: u64,
}

#[derive(Serialize)]
struct OverviewResponseDto {
    range: &'static str,
    generated_at: String,
    total_tokens: TokenCounts,
    total_api_cost_nanodollars: u64,
    total_plan_price_nanodollars: Option<u64>,
    overall_roi_bps: Option<u64>,
    active_machine_count: usize,
    total_machine_count: usize,
    session_count: u64,
    subagent_share_bps: u64,
    cache_hit_ratio_bps: u64,
    by_tool: Vec<ToolRoiSummaryDto>,
    burn_series: Vec<BurnPointDto>,
    machines: Vec<MachineSummaryDto>,
    unpriced_models: Vec<String>,
    unpriced_events: u64,
}

pub(crate) async fn overview_route(
    State(state): State<HubState>,
    Query(query): Query<OverviewQuery>,
) -> Response {
    let now_us = state.clock.now_us();
    let (range_label, since_us) = match parse_range(query.range.as_deref(), now_us) {
        Ok(parsed) => parsed,
        Err(err) => return bad_request(err),
    };

    let catalog = state.price_catalog();
    let subscriptions = state.with_active(|c| c.subscriptions.clone());
    let plan_prices = resolve_plan_prices(&subscriptions);
    let pricing_cfg = PricingConfig {
        plan_prices_nanodollars: plan_prices.by_tool.clone(),
    };

    let rows = match state.store.query_usage_events(&UsageQueryFilter {
        since_us,
        ..UsageQueryFilter::default()
    }) {
        Ok(rows) => rows,
        Err(err) => return error_response(&store_err(err)),
    };

    let machines = match build_machine_summaries(&state, now_us, &catalog) {
        Ok(m) => m,
        Err(resp) => return resp,
    };

    let raw_events: Vec<UsageEvent> = rows.iter().map(|r| r.event.clone()).collect();
    let report = price_events(&raw_events, &catalog, &pricing_cfg);

    let mut total_tokens = TokenCounts::default();
    let mut subagent_tokens = 0u64;
    let mut sessions_all: BTreeSet<(String, Tool, String)> = BTreeSet::new();
    let mut tokens_by_tool: BTreeMap<Tool, TokenCounts> = BTreeMap::new();
    let mut events_by_tool: BTreeMap<Tool, u64> = BTreeMap::new();
    let mut sessions_by_tool: BTreeMap<Tool, BTreeSet<(String, String)>> = BTreeMap::new();
    let mut events_by_day: BTreeMap<String, Vec<UsageEvent>> = BTreeMap::new();
    let mut tokens_by_day: BTreeMap<String, u64> = BTreeMap::new();

    for row in &rows {
        let ev = &row.event;
        total_tokens = total_tokens.saturating_add(&ev.tokens);
        if ev.is_subagent {
            subagent_tokens = subagent_tokens.saturating_add(ev.tokens.total());
        }
        sessions_all.insert((row.machine_id.clone(), ev.tool, ev.session_id.clone()));

        let t_tok = tokens_by_tool.entry(ev.tool).or_default();
        *t_tok = t_tok.saturating_add(&ev.tokens);
        let t_cnt = events_by_tool.entry(ev.tool).or_insert(0);
        *t_cnt = t_cnt.saturating_add(1);
        sessions_by_tool
            .entry(ev.tool)
            .or_default()
            .insert((row.machine_id.clone(), ev.session_id.clone()));

        let day = ev.timestamp.strftime("%Y-%m-%d").to_string();
        events_by_day
            .entry(day.clone())
            .or_default()
            .push(ev.clone());
        let d_tok = tokens_by_day.entry(day).or_insert(0);
        *d_tok = d_tok.saturating_add(ev.tokens.total());
    }

    let by_tool: Vec<ToolRoiSummaryDto> = ALL_TOOLS
        .into_iter()
        .map(|tool| {
            let (plan_id, plan_label) = plan_display_for_tool(&subscriptions, tool);
            let plan_nano = plan_prices.by_tool.get(&tool).copied().unwrap_or(0);
            let api_cost = report.cost_by_tool.get(&tool).copied().unwrap_or(0);
            ToolRoiSummaryDto {
                tool,
                plan_id,
                plan_label,
                plan_price_nanodollars: (plan_nano > 0).then_some(plan_nano),
                api_cost_nanodollars: api_cost,
                roi_bps: compute_roi_bps(api_cost, plan_nano),
                tokens: tokens_by_tool.get(&tool).copied().unwrap_or_default(),
                event_count: events_by_tool.get(&tool).copied().unwrap_or(0),
                session_count: sessions_by_tool
                    .get(&tool)
                    .map_or(0, |s| u64::try_from(s.len()).unwrap_or(u64::MAX)),
            }
        })
        .collect();

    let empty_cfg = PricingConfig::default();
    let burn_series: Vec<BurnPointDto> = events_by_day
        .into_iter()
        .map(|(bucket, day_events)| {
            let day_report = price_events(&day_events, &catalog, &empty_cfg);
            BurnPointDto {
                claude_code_nanodollars: day_report
                    .cost_by_tool
                    .get(&Tool::ClaudeCode)
                    .copied()
                    .unwrap_or(0),
                codex_nanodollars: day_report
                    .cost_by_tool
                    .get(&Tool::Codex)
                    .copied()
                    .unwrap_or(0),
                antigravity_nanodollars: day_report
                    .cost_by_tool
                    .get(&Tool::Antigravity)
                    .copied()
                    .unwrap_or(0),
                total_nanodollars: day_report.total_cost_nanodollars,
                total_tokens: tokens_by_day.get(&bucket).copied().unwrap_or(0),
                bucket,
            }
        })
        .collect();

    let total_input_side = total_tokens
        .input_tokens
        .saturating_add(total_tokens.cache_read_tokens)
        .saturating_add(total_tokens.cache_write_5m_tokens)
        .saturating_add(total_tokens.cache_write_1h_tokens);

    let total_plan =
        (plan_prices.overall_nanodollars > 0).then_some(plan_prices.overall_nanodollars);
    let overall_roi_bps = compute_roi_bps(
        report.total_cost_nanodollars,
        plan_prices.overall_nanodollars,
    );
    let active_machine_count = machines.iter().filter(|m| m.status == "online").count();
    let total_machine_count = machines.len();

    let dto = OverviewResponseDto {
        range: range_label,
        generated_at: format_ts_us(now_us),
        total_tokens,
        total_api_cost_nanodollars: report.total_cost_nanodollars,
        total_plan_price_nanodollars: total_plan,
        overall_roi_bps,
        active_machine_count,
        total_machine_count,
        session_count: u64::try_from(sessions_all.len()).unwrap_or(u64::MAX),
        subagent_share_bps: ratio_bps(subagent_tokens, total_tokens.total()),
        cache_hit_ratio_bps: ratio_bps(total_tokens.cache_read_tokens, total_input_side),
        by_tool,
        burn_series,
        machines,
        unpriced_models: report.unpriced_models.into_iter().collect(),
        unpriced_events: report.unpriced_events,
    };
    (StatusCode::OK, Json(dto)).into_response()
}

#[derive(Deserialize)]
pub(crate) struct AttributionQuery {
    by: Option<String>,
    range: Option<String>,
    tool: Option<String>,
    machine_id: Option<String>,
    subagents: Option<String>,
}

#[derive(Copy, Clone, Eq, PartialEq)]
enum AttributionDim {
    Machine,
    Project,
    Tool,
    Model,
    Subagent,
    Day,
}

impl AttributionDim {
    fn parse(raw: Option<&str>) -> Result<Self, String> {
        match raw.unwrap_or("project") {
            "machine" => Ok(Self::Machine),
            "project" => Ok(Self::Project),
            "tool" => Ok(Self::Tool),
            "model" => Ok(Self::Model),
            "subagent" => Ok(Self::Subagent),
            "day" => Ok(Self::Day),
            other => Err(format!(
                "invalid attribution grouping `{other}`; expected machine, project, tool, model, subagent, or day"
            )),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Machine => "machine",
            Self::Project => "project",
            Self::Tool => "tool",
            Self::Model => "model",
            Self::Subagent => "subagent",
            Self::Day => "day",
        }
    }
}

#[derive(Serialize)]
struct ByToolNanodollarsDto {
    claude_code: u64,
    codex: u64,
    antigravity: u64,
}

#[derive(Serialize)]
struct AttributionRowDto {
    key: String,
    label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool: Option<Tool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    machine_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    is_subagent: Option<bool>,
    tokens: TokenCounts,
    total_tokens: u64,
    cost_nanodollars: u64,
    share_bps: u64,
    event_count: u64,
    session_count: u64,
    by_tool_nanodollars: ByToolNanodollarsDto,
}

#[derive(Serialize)]
struct AttributionResponseDto {
    group_by: &'static str,
    range: &'static str,
    total_cost_nanodollars: u64,
    total_tokens: u64,
    rows: Vec<AttributionRowDto>,
}

struct GroupAccumulator {
    label: String,
    tool: Option<Tool>,
    machine_id: Option<String>,
    is_subagent: Option<bool>,
    tokens: TokenCounts,
    events: Vec<UsageEvent>,
    sessions: BTreeSet<(String, Tool, String)>,
}

pub(crate) async fn attribution_route(
    State(state): State<HubState>,
    Query(query): Query<AttributionQuery>,
) -> Response {
    let now_us = state.clock.now_us();
    let dim = match AttributionDim::parse(query.by.as_deref()) {
        Ok(d) => d,
        Err(err) => return bad_request(err),
    };
    let (range_label, since_us) = match parse_range(query.range.as_deref(), now_us) {
        Ok(r) => r,
        Err(err) => return bad_request(err),
    };
    let tool = match parse_optional_tool(query.tool.as_deref()) {
        Ok(t) => t,
        Err(err) => return bad_request(err),
    };
    let subagents = match parse_subagent_filter(query.subagents.as_deref()) {
        Ok(s) => s,
        Err(err) => return bad_request(err),
    };
    let machine_id = query
        .machine_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "all")
        .map(str::to_owned);

    let events = match state.store.query_usage_events(&UsageQueryFilter {
        since_us,
        until_us: None,
        tool,
        machine_id,
        subagents,
    }) {
        Ok(evs) => evs,
        Err(err) => return error_response(&store_err(err)),
    };

    let hostnames: BTreeMap<String, String> = match state.store.list_machine_records() {
        Ok(recs) => recs
            .into_iter()
            .map(|r| (r.machine_id, r.hostname))
            .collect(),
        Err(err) => return error_response(&store_err(err)),
    };

    let catalog = state.price_catalog();
    let empty_cfg = PricingConfig::default();

    let mut groups: BTreeMap<String, GroupAccumulator> = BTreeMap::new();
    let mut total_tokens = 0u64;
    let mut all_raw_events = Vec::with_capacity(events.len());

    for HubUsageEvent {
        machine_id: m_id,
        event,
    } in events
    {
        total_tokens = total_tokens.saturating_add(event.tokens.total());
        all_raw_events.push(event.clone());

        let (key, label, row_tool, row_machine, row_subagent) = match dim {
            AttributionDim::Machine => {
                let lbl = hostnames
                    .get(&m_id)
                    .cloned()
                    .unwrap_or_else(|| m_id.clone());
                (m_id.clone(), lbl, None, Some(m_id.clone()), None)
            }
            AttributionDim::Project => {
                let key = event
                    .project
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("unattributed")
                    .to_owned();
                let lbl = short_project_label(event.project.as_deref());
                (key, lbl, None, None, None)
            }
            AttributionDim::Tool => (
                event.tool.as_str().to_owned(),
                tool_display_label(event.tool).to_owned(),
                Some(event.tool),
                None,
                None,
            ),
            AttributionDim::Model => (
                event.model.clone(),
                event.model.clone(),
                Some(event.tool),
                None,
                None,
            ),
            AttributionDim::Subagent => {
                if event.is_subagent {
                    (
                        "subagent".to_owned(),
                        "Subagent Workers".to_owned(),
                        None,
                        None,
                        Some(true),
                    )
                } else {
                    (
                        "primary".to_owned(),
                        "Primary Sessions".to_owned(),
                        None,
                        None,
                        Some(false),
                    )
                }
            }
            AttributionDim::Day => {
                let day = event.timestamp.strftime("%Y-%m-%d").to_string();
                (day.clone(), day, None, None, None)
            }
        };

        let entry = groups.entry(key).or_insert_with(|| GroupAccumulator {
            label,
            tool: row_tool,
            machine_id: row_machine,
            is_subagent: row_subagent,
            tokens: TokenCounts::default(),
            events: Vec::new(),
            sessions: BTreeSet::new(),
        });
        entry.tokens = entry.tokens.saturating_add(&event.tokens);
        entry
            .sessions
            .insert((m_id, event.tool, event.session_id.clone()));
        entry.events.push(event);
    }

    let total_cost_nanodollars =
        price_events(&all_raw_events, &catalog, &empty_cfg).total_cost_nanodollars;

    let mut rows: Vec<AttributionRowDto> = groups
        .into_iter()
        .map(|(key, acc)| {
            let priced = price_events(&acc.events, &catalog, &empty_cfg);
            let row_tokens = acc.tokens.total();
            let share_bps = if total_cost_nanodollars > 0 {
                ratio_bps(priced.total_cost_nanodollars, total_cost_nanodollars)
            } else {
                ratio_bps(row_tokens, total_tokens)
            };
            AttributionRowDto {
                key,
                label: acc.label,
                tool: acc.tool,
                machine_id: acc.machine_id,
                is_subagent: acc.is_subagent,
                tokens: acc.tokens,
                total_tokens: row_tokens,
                cost_nanodollars: priced.total_cost_nanodollars,
                share_bps,
                event_count: u64::try_from(acc.events.len()).unwrap_or(u64::MAX),
                session_count: u64::try_from(acc.sessions.len()).unwrap_or(u64::MAX),
                by_tool_nanodollars: ByToolNanodollarsDto {
                    claude_code: priced
                        .cost_by_tool
                        .get(&Tool::ClaudeCode)
                        .copied()
                        .unwrap_or(0),
                    codex: priced.cost_by_tool.get(&Tool::Codex).copied().unwrap_or(0),
                    antigravity: priced
                        .cost_by_tool
                        .get(&Tool::Antigravity)
                        .copied()
                        .unwrap_or(0),
                },
            }
        })
        .collect();

    if dim == AttributionDim::Day {
        rows.sort_by(|a, b| b.key.cmp(&a.key));
    } else {
        rows.sort_by(|a, b| {
            b.cost_nanodollars
                .cmp(&a.cost_nanodollars)
                .then_with(|| b.total_tokens.cmp(&a.total_tokens))
                .then_with(|| a.key.cmp(&b.key))
        });
    }

    (
        StatusCode::OK,
        Json(AttributionResponseDto {
            group_by: dim.as_str(),
            range: range_label,
            total_cost_nanodollars,
            total_tokens,
            rows,
        }),
    )
        .into_response()
}

#[derive(Deserialize)]
pub(crate) struct SessionsQuery {
    tool: Option<String>,
    machine_id: Option<String>,
    q: Option<String>,
}

#[derive(Serialize)]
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
    total_tokens: u64,
    cost_nanodollars: u64,
    event_count: u64,
    subagent_count: u64,
    has_traces: bool,
}

fn dominant_model(events: &[UsageEvent]) -> String {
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

fn duration_ms(first_us: i64, last_us: i64) -> u64 {
    let diff = last_us.saturating_sub(first_us);
    u64::try_from(diff).unwrap_or(0) / 1_000
}

fn build_session_summary(
    rollup: &SessionRollup,
    hostname: String,
    events: &[UsageEvent],
    subagent_count: u64,
    has_traces: bool,
    catalog: &PriceCatalog,
) -> SessionSummaryDto {
    let cost = price_events(events, catalog, &PricingConfig::default()).total_cost_nanodollars;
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
        cost_nanodollars: cost,
        event_count: rollup.event_count,
        subagent_count,
        has_traces,
    }
}

pub(crate) async fn sessions_route(
    State(state): State<HubState>,
    Query(query): Query<SessionsQuery>,
) -> Response {
    let tool = match parse_optional_tool(query.tool.as_deref()) {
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
    let all_events = match state.store.query_usage_events(&UsageQueryFilter::default()) {
        Ok(evs) => evs,
        Err(err) => return error_response(&store_err(err)),
    };
    let mut events_by_session: BTreeMap<(String, Tool, String), Vec<UsageEvent>> = BTreeMap::new();
    for row in all_events {
        events_by_session
            .entry((row.machine_id, row.event.tool, row.event.session_id.clone()))
            .or_default()
            .push(row.event);
    }

    let catalog = state.price_catalog();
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
        Json(json!({ "sessions": summaries, "total": total })),
    )
        .into_response()
}

#[derive(Deserialize)]
pub(crate) struct OptionalToolQuery {
    tool: Option<String>,
}

#[derive(Serialize)]
struct SessionStepDto {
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
    cost_nanodollars: u64,
}

#[derive(Serialize)]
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
    cost_nanodollars: u64,
    event_count: u64,
    children: Vec<SessionTreeNodeDto>,
}

#[derive(Serialize)]
struct SessionDetailResponseDto {
    session: SessionSummaryDto,
    tree: SessionTreeNodeDto,
    steps: Vec<SessionStepDto>,
}

fn build_tree_node(
    node: &SessionRollup,
    children_map: &BTreeMap<String, Vec<&SessionRollup>>,
    events_by_session: &BTreeMap<String, Vec<UsageEvent>>,
    catalog: &PriceCatalog,
    visited: &mut BTreeSet<String>,
) -> SessionTreeNodeDto {
    let evs = events_by_session
        .get(&node.session_id)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let model = dominant_model(evs);
    let cost = price_events(evs, catalog, &PricingConfig::default()).total_cost_nanodollars;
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
        cost_nanodollars: cost,
        event_count: node.event_count,
        children,
    }
}

pub(crate) async fn session_detail_route(
    State(state): State<HubState>,
    UrlPath((machine_id, session_id)): UrlPath<(String, String)>,
    Query(query): Query<OptionalToolQuery>,
) -> Response {
    let tool = match parse_optional_tool(query.tool.as_deref()) {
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

    let catalog = state.price_catalog();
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
    let mut steps = Vec::with_capacity(detail.steps.len());
    for (idx, ev) in detail.steps.iter().enumerate() {
        let ts_us = ev.timestamp.as_microsecond();
        let offset = duration_ms(start_us, ts_us);
        let step_dur = detail
            .steps
            .get(idx + 1)
            .map(|next| duration_ms(ts_us, next.timestamp.as_microsecond()).max(1_000))
            .unwrap_or(1_000);
        let step_cost =
            price_events(std::slice::from_ref(ev), &catalog, &empty_cfg).total_cost_nanodollars;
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
            cost_nanodollars: step_cost,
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

fn doc_kind_to_role(kind: tokonomi_core::trace::TraceDocKind) -> &'static str {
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

#[derive(Serialize)]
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
    role: &'static str,
    snippet: String,
    token_count: u64,
}

pub(crate) async fn trace_search_route(
    State(state): State<HubState>,
    Query(query): Query<TraceSearchQuery>,
) -> Response {
    let started = Instant::now();
    let tool = match parse_optional_tool(query.tool.as_deref()) {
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

    let hits = match state.store.search_traces(&q_text, &filter, limit) {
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
        .enumerate()
        .map(|(idx, hit)| {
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
                    idx
                ),
                machine_id: hit.machine_id,
                machine_hostname: host,
                session_id: hit.session_id,
                tool: hit.tool,
                project,
                model: String::new(),
                source_hash: hit.source_hash,
                seq: hit.seq,
                timestamp: ts,
                turn_index: idx,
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
        Json(json!({
            "query": q_text,
            "total_hits": total_hits,
            "elapsed_ms": elapsed_ms,
            "hits": dto_hits,
        })),
    )
        .into_response()
}

#[derive(Serialize)]
struct TraceTurnDto {
    turn_index: usize,
    timestamp: Option<String>,
    role: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_name: Option<String>,
    content: String,
}

#[derive(Serialize)]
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
    let tool = match parse_optional_tool(query.tool.as_deref()) {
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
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
    let tool = match parse_optional_tool(req.tool.as_deref()) {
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
            Json(json!({
                "deleted_chunks": report.chunks_deleted,
                "deleted_sessions": report.sessions_deleted,
                "usage_events_preserved": true,
            })),
        )
            .into_response(),
        Err(err) => error_response(&err),
    }
}

pub(crate) async fn spa_fallback_route(method: Method, uri: Uri, headers: HeaderMap) -> Response {
    let if_none_match = headers.get(IF_NONE_MATCH).and_then(|v| v.to_str().ok());
    match resolve_asset(&EmbeddedAssets, uri.path(), if_none_match) {
        AssetLookup::NotFound => StatusCode::NOT_FOUND.into_response(),
        AssetLookup::NotModified {
            etag,
            cache_control,
        } => {
            if method != Method::GET && method != Method::HEAD {
                return StatusCode::METHOD_NOT_ALLOWED.into_response();
            }
            let mut resp = StatusCode::NOT_MODIFIED.into_response();
            if let Ok(v) = HeaderValue::from_str(&etag) {
                resp.headers_mut().insert(ETAG, v);
            }
            resp.headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static(cache_control));
            resp
        }
        AssetLookup::Found(asset) => {
            if method != Method::GET && method != Method::HEAD {
                return StatusCode::METHOD_NOT_ALLOWED.into_response();
            }
            let body = if method == Method::HEAD {
                Body::empty()
            } else {
                Body::from(asset.body)
            };
            let mut resp = (StatusCode::OK, body).into_response();
            resp.headers_mut()
                .insert(CONTENT_TYPE, HeaderValue::from_static(asset.content_type));
            resp.headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static(asset.cache_control));
            if let Ok(v) = HeaderValue::from_str(&asset.etag) {
                resp.headers_mut().insert(ETAG, v);
            }
            resp
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_exclusion_handles_exact_prefix_glob_root_and_empty() {
        let patterns = vec![
            "/Users/Dev/Private".to_owned(),
            "github.com/org/secret/*".to_owned(),
            "  ".to_owned(),
        ];
        assert!(!is_project_excluded(None, &patterns));
        assert!(!is_project_excluded(Some(""), &patterns));
        assert!(!is_project_excluded(Some("   "), &patterns));
        assert!(is_project_excluded(Some("/users/dev/private"), &patterns));
        assert!(is_project_excluded(Some("/users/dev/private/"), &patterns));
        assert!(is_project_excluded(
            Some("/Users/Dev/Private/sub/dir"),
            &patterns
        ));
        assert!(!is_project_excluded(Some("/Users/Dev/Private2"), &patterns));
        assert!(is_project_excluded(
            Some("GitHub.com/Org/Secret/repo"),
            &patterns
        ));
        assert!(is_project_excluded(
            Some("github.com/org/secret"),
            &patterns
        ));
        assert!(!is_project_excluded(
            Some("github.com/org/secret-2"),
            &patterns
        ));
        assert!(is_project_excluded(Some("/anything"), &["/".to_owned()]));
        assert!(!is_project_excluded(
            Some("relative/path"),
            &["/".to_owned()]
        ));
    }

    #[test]
    fn range_and_ratio_and_machine_status_boundaries_are_exact() {
        let now = 100 * DAY_US;
        assert_eq!(parse_range(None, now), Ok(("30d", Some(70 * DAY_US))));
        assert_eq!(
            parse_range(Some("24h"), now),
            Ok(("24h", Some(99 * DAY_US)))
        );
        assert_eq!(parse_range(Some("7d"), now), Ok(("7d", Some(93 * DAY_US))));
        assert_eq!(
            parse_range(Some("90d"), now),
            Ok(("90d", Some(10 * DAY_US)))
        );
        assert_eq!(parse_range(Some("all"), now), Ok(("all", None)));
        assert!(parse_range(Some("invalid"), now).is_err());

        assert_eq!(ratio_bps(0, 0), 0);
        assert_eq!(ratio_bps(1, 2), 5_000);
        assert_eq!(ratio_bps(3, 4), 7_500);

        assert_eq!(short_project_label(None), "unattributed");
        assert_eq!(short_project_label(Some("")), "unattributed");
        assert_eq!(
            short_project_label(Some("/Users/dev/tokonomi/")),
            "dev/tokonomi"
        );
        assert_eq!(short_project_label(Some("solo")), "solo");

        let base = MachineRecord {
            machine_id: "m_1".to_owned(),
            hostname: "h".to_owned(),
            os: None,
            arch: None,
            agent_version: None,
            last_seen_at_us: Some(now - ONLINE_WINDOW_US),
            created_at_us: 1,
            revoked_at_us: None,
        };
        assert_eq!(machine_status(&base, now), "online");
        let stale = MachineRecord {
            last_seen_at_us: Some(now - ONLINE_WINDOW_US - 1),
            ..base.clone()
        };
        assert_eq!(machine_status(&stale, now), "offline");
        let never_seen = MachineRecord {
            last_seen_at_us: None,
            ..base.clone()
        };
        assert_eq!(machine_status(&never_seen, now), "offline");
        let revoked = MachineRecord {
            revoked_at_us: Some(now),
            ..base
        };
        assert_eq!(machine_status(&revoked, now), "revoked");
    }

    fn event_with_model(model: &str) -> UsageEvent {
        UsageEvent {
            event_id: String::new(),
            tool: Tool::ClaudeCode,
            model: model.to_owned(),
            session_id: "s".to_owned(),
            is_subagent: false,
            subagent_id: None,
            timestamp: Timestamp::UNIX_EPOCH,
            tokens: TokenCounts::default(),
            project: None,
            parent_session_id: None,
        }
    }

    fn sub(provider: &str, plan: &str) -> Subscription {
        Subscription {
            provider: provider.to_owned(),
            plan: plan.to_owned(),
            custom_monthly_nanodollars: None,
        }
    }

    #[test]
    fn display_helpers_format_labels_plans_models_durations_and_roles() {
        assert_eq!(format_ts_us(1_500_000), "1970-01-01T00:00:01.5Z");
        assert_eq!(parse_optional_tool(Some("all")), Ok(None));
        assert_eq!(parse_optional_tool(Some(" ")), Ok(None));
        assert_eq!(parse_optional_tool(Some("codex")), Ok(Some(Tool::Codex)));
        assert!(parse_optional_tool(Some("cursor")).is_err());

        assert_eq!(tool_display_label(Tool::ClaudeCode), "Claude Code");
        assert_eq!(tool_display_label(Tool::Codex), "OpenAI Codex");
        assert_eq!(tool_display_label(Tool::Antigravity), "Antigravity");

        let subs = vec![
            sub("anthropic", "pro"),
            sub("openai", "plus"),
            sub("anthropic", "max_5x"),
        ];
        assert_eq!(
            plan_display_for_tool(&subs, Tool::ClaudeCode),
            (
                Some("pro, max_5x".to_owned()),
                Some("anthropic/pro + anthropic/max_5x".to_owned())
            )
        );
        assert_eq!(
            plan_display_for_tool(&subs, Tool::Codex),
            (Some("plus".to_owned()), Some("openai/plus".to_owned()))
        );
        assert_eq!(
            plan_display_for_tool(&subs, Tool::Antigravity),
            (None, None)
        );

        let evs: Vec<UsageEvent> = ["b", "", "a", "b", "", ""]
            .into_iter()
            .map(event_with_model)
            .collect();
        assert_eq!(dominant_model(&evs), "b");
        let tie: Vec<UsageEvent> = ["b", "a"].into_iter().map(event_with_model).collect();
        assert_eq!(dominant_model(&tie), "a");
        assert_eq!(dominant_model(&[event_with_model("")]), "unknown");

        assert_eq!(duration_ms(1_000, 3_500_000), 3_499);
        assert_eq!(duration_ms(5_000, 1_000), 0);

        use tokonomi_core::trace::TraceDocKind;
        assert_eq!(doc_kind_to_role(TraceDocKind::Prompt), "user");
        assert_eq!(doc_kind_to_role(TraceDocKind::Reply), "assistant");
        assert_eq!(doc_kind_to_role(TraceDocKind::ToolCall), "tool_call");
        assert_eq!(doc_kind_to_role(TraceDocKind::ToolOutput), "tool_result");
    }
}
