use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use tokonomi_core::config::{Subscription, provider_for_tool, resolve_plan_prices};
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent};
use tokonomi_core::pricing::{PricingConfig, compute_roi_bps, price_events};
use tokonomi_hub_store::UsageQueryFilter;
use ts_rs::TS;

use super::machines::{MachineSummaryDto, build_machine_summaries};
use super::{bad_request, format_ts_us, parse_range, ratio_bps};
use crate::{HubState, error_response, store_err};

const ALL_TOOLS: [Tool; 3] = [Tool::ClaudeCode, Tool::Codex, Tool::Antigravity];

pub(super) fn plan_display_for_tool(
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

#[derive(Deserialize)]
pub(crate) struct OverviewQuery {
    range: Option<String>,
}

#[derive(Serialize, TS)]
#[ts(rename = "ToolRoiSummary")]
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

#[derive(Serialize, TS)]
#[ts(rename = "BurnPoint")]
struct BurnPointDto {
    bucket: String,
    claude_code_nanodollars: u64,
    codex_nanodollars: u64,
    antigravity_nanodollars: u64,
    total_nanodollars: u64,
    total_tokens: u64,
}

#[derive(Serialize, TS)]
#[ts(export, rename = "OverviewResponse")]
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
    auto_review_estimates: BTreeMap<String, u64>,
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
        auto_review_estimates: report.auto_review_estimates,
        unpriced_models: report.unpriced_models.into_iter().collect(),
        unpriced_events: report.unpriced_events,
    };
    (StatusCode::OK, Json(dto)).into_response()
}
