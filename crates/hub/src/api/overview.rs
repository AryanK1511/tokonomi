use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::extract::{RawQuery, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use tokonomi_core::billing::spend;
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent};
use tokonomi_core::pricing::{grouped_prices, price_events};
use tokonomi_hub_store::UsageQueryFilter;
use ts_rs::TS;

use super::billing::{SpendDto, billing_period, monthly_billing};
use super::machines::{MachineSummaryDto, build_machine_summaries};
use super::{bad_request, format_ts_us, parse_range, ratio_bps};
use crate::{HubState, error_response, store_err};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OverviewQuery {
    range: Option<String>,
    month: Option<String>,
    time_zone: Option<String>,
}

#[derive(Serialize, TS)]
#[ts(export, rename = "ToolUsageSummary")]
struct ToolUsageSummaryDto {
    tool: Tool,
    #[ts(type = "number | bigint")]
    cost_nanodollars: u64,
    tokens: TokenCounts,
    event_count: u64,
    unpriced_events: u64,
    session_count: u64,
}

#[derive(Serialize, TS)]
#[ts(rename = "BurnPoint")]
struct BurnPointDto {
    bucket: String,
    by_tool_nanodollars: super::ByToolNanodollars,
    #[ts(type = "number | bigint")]
    total_nanodollars: u64,
    #[ts(type = "number | bigint")]
    total_tokens: u64,
}

#[derive(Serialize, TS)]
#[ts(export, rename = "OverviewResponse")]
struct OverviewResponseDto {
    range: &'static str,
    generated_at: String,
    total_tokens: TokenCounts,
    #[ts(type = "number | bigint")]
    cost_nanodollars: u64,
    #[serde(flatten)]
    spend: SpendDto,
    month: String,
    time_zone: String,
    is_current_month: bool,
    total_plan_price_nanodollars: Option<String>,
    #[ts(type = "number | bigint | null")]
    overall_roi_bps: Option<u64>,
    active_machine_count: usize,
    total_machine_count: usize,
    session_count: u64,
    subagent_share_bps: u64,
    cache_hit_ratio_bps: u64,
    by_tool: Vec<ToolUsageSummaryDto>,
    burn_series: Vec<BurnPointDto>,
    machines: Vec<MachineSummaryDto>,
    auto_review_estimates: BTreeMap<String, u64>,
    unpriced_models: Vec<String>,
    unpriced_events: u64,
}

pub(crate) async fn overview_route(
    State(state): State<HubState>,
    RawQuery(raw): RawQuery,
) -> Response {
    let (query, selected) = match super::report_query::<OverviewQuery>(&state, raw.as_deref()) {
        Ok(parsed) => parsed,
        Err(e) => return bad_request(e),
    };
    let now_us = state.clock.now_us();
    let (range_label, since_us) = match parse_range(query.range.as_deref(), now_us) {
        Ok(parsed) => parsed,
        Err(err) => return bad_request(err),
    };

    let config = state.with_document(Clone::clone);
    let catalog = config.configured_prices(state.price_catalog());
    let (month, zone) = match billing_period(
        &config,
        query.month.as_deref(),
        query.time_zone.as_deref(),
        now_us,
    ) {
        Ok(period) => period,
        Err(response) => return response,
    };
    // ROI covers the entire reporting month regardless of the activity filters.
    let monthly = match monthly_billing(&state, &config, &catalog, &month) {
        Ok(report) => report.overall,
        Err(response) => return response,
    };

    let mut rows = match state.store.query_usage_events(&UsageQueryFilter {
        since_us,
        ..UsageQueryFilter::default()
    }) {
        Ok(rows) => rows,
        Err(err) => return error_response(&store_err(err)),
    };

    rows.retain(|row| selected.is_empty() || selected.contains(&row.event.tool));
    let machines = match build_machine_summaries(&state, now_us, &catalog, &selected) {
        Ok(m) => m,
        Err(resp) => return resp,
    };

    let raw_events: Vec<UsageEvent> = rows.iter().map(|r| r.event.clone()).collect();
    let report = price_events(&raw_events, &catalog);
    let activity_spend = spend(
        &config,
        &catalog,
        rows.iter().map(|row| (row.machine_id.as_str(), &row.event)),
    );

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

        let day = zone.to_datetime(ev.timestamp).date().to_string();
        events_by_day
            .entry(day.clone())
            .or_default()
            .push(ev.clone());
        let d_tok = tokens_by_day.entry(day).or_insert(0);
        *d_tok = d_tok.saturating_add(ev.tokens.total());
    }

    let by_tool: Vec<ToolUsageSummaryDto> = tokens_by_tool
        .into_iter()
        .map(|(tool, tokens)| ToolUsageSummaryDto {
            tool,
            cost_nanodollars: report.cost_by_tool.get(&tool).copied().unwrap_or_default(),
            tokens,
            unpriced_events: report.unpriced_by_tool.get(&tool).copied().unwrap_or(0),
            event_count: events_by_tool.get(&tool).copied().unwrap_or(0),
            session_count: sessions_by_tool
                .get(&tool)
                .map_or(0, |s| u64::try_from(s.len()).unwrap_or(u64::MAX)),
        })
        .collect();

    let prices = grouped_prices(
        events_by_day
            .iter()
            .map(|(key, events)| (key, events.as_slice())),
        &catalog,
        report.total_cost_nanodollars,
    );
    let burn_series: Vec<BurnPointDto> = prices
        .into_iter()
        .map(|(bucket, day)| BurnPointDto {
            by_tool_nanodollars: super::ByToolNanodollars(day.by_tool),
            total_nanodollars: day.total_nanodollars,
            total_tokens: tokens_by_day.get(&bucket).copied().unwrap_or(0),
            bucket,
        })
        .collect();

    let total_input_side = total_tokens
        .input_tokens
        .saturating_add(total_tokens.cache_read_tokens)
        .saturating_add(total_tokens.cache_write_5m_tokens)
        .saturating_add(total_tokens.cache_write_1h_tokens);

    let active_machine_count = machines.iter().filter(|m| m.status == "online").count();
    let total_machine_count = machines.len();

    let dto = OverviewResponseDto {
        range: range_label,
        generated_at: format_ts_us(now_us),
        total_tokens,
        cost_nanodollars: report.total_cost_nanodollars,
        spend: activity_spend.into(),
        month: month.label,
        time_zone: zone.iana_name().unwrap_or("UTC").to_owned(),
        is_current_month: month.is_current,
        total_plan_price_nanodollars: monthly.effective_cost_nanodollars.map(|n| n.to_string()),
        overall_roi_bps: monthly.roi_bps,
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
