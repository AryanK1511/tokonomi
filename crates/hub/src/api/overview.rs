use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::extract::{RawQuery, State};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use tokonomi_core::billing::reported_charges;
use tokonomi_core::model::{TokenCounts, Tool};
use tokonomi_core::pricing::price_events;
use ts_rs::TS;

use super::activity::Activity;
use super::buckets::BurnPointDto;
use super::groups::SessionGroups;
use crate::HubState;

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
#[ts(export, rename = "OverviewResponse")]
struct OverviewResponseDto {
    range: &'static str,
    interval: &'static str,
    #[ts(type = "number | null")]
    since_us: Option<i64>,
    #[ts(type = "number")]
    until_us: i64,
    #[ts(optional)]
    pricing: Option<tokonomi_core::pricing::PricingDetails>,
    total_tokens: TokenCounts,
    #[ts(type = "number | bigint")]
    cost_nanodollars: u64,
    actual_spend_nanodollars: Option<String>,
    time_zone: String,
    session_count: u64,
    by_tool: Vec<ToolUsageSummaryDto>,
    burn_series: Vec<BurnPointDto>,
    unpriced_models: Vec<String>,
    unpriced_events: u64,
}

pub(crate) async fn overview_route(
    State(state): State<HubState>,
    RawQuery(raw): RawQuery,
) -> Result<impl IntoResponse, Response> {
    let (scope, rows) = Activity::load(&state, raw.as_deref(), &[])?;
    let config = &scope.config;
    let catalog = state.configured_prices(config);
    let zone = &scope.zone;
    let report = price_events(rows.iter().map(|r| &r.event), &catalog);
    let charges = reported_charges(rows.iter().map(|row| &row.event));

    let mut total_tokens = TokenCounts::default();
    let groups = SessionGroups::load(&state)?;
    let mut tokens_by_tool: BTreeMap<Tool, TokenCounts> = BTreeMap::new();
    let mut events_by_tool: BTreeMap<Tool, u64> = BTreeMap::new();
    let mut sessions_by_tool: BTreeMap<Tool, BTreeSet<(String, String)>> = BTreeMap::new();
    for row in &rows {
        let ev = &row.event;
        total_tokens = total_tokens.saturating_add(&ev.tokens);
        let root = groups.event_root(&row.machine_id, ev);

        let t_tok = tokens_by_tool.entry(ev.tool).or_default();
        *t_tok = t_tok.saturating_add(&ev.tokens);
        let t_cnt = events_by_tool.entry(ev.tool).or_insert(0);
        *t_cnt = t_cnt.saturating_add(1);
        sessions_by_tool
            .entry(ev.tool)
            .or_default()
            .insert((root.0, root.2));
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

    let burn_series = scope.series(&rows, &catalog, report.total_cost_nanodollars)?;
    let session_count = by_tool.iter().map(|t| t.session_count).sum();
    let dto = OverviewResponseDto {
        range: scope.range,
        interval: scope.interval,
        since_us: scope
            .since_us
            .or_else(|| burn_series.first().map(|p| p.start_us)),
        until_us: scope.until_us,
        total_tokens,
        cost_nanodollars: report.total_cost_nanodollars,
        actual_spend_nanodollars: charges.map(|amount| amount.to_string()),
        time_zone: zone.iana_name().unwrap_or("UTC").to_owned(),
        session_count,
        by_tool,
        burn_series,
        pricing: Some(report.pricing),
        unpriced_models: report.unpriced_models.into_iter().collect(),
        unpriced_events: report.unpriced_events,
    };
    Ok(Json(dto))
}
