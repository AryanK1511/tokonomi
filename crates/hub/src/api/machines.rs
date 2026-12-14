use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use tokonomi_core::model::{Tool, UsageEvent};
use tokonomi_core::pricing::{ConfiguredPrices, PricingConfig, price_events};
use tokonomi_hub_store::{MachineRecord, UsageQueryFilter};
use ts_rs::TS;

use super::{DAY_US, format_ts_us};
use crate::{HubState, error_response, store_err};

pub(super) const ONLINE_WINDOW_US: i64 = 600_000_000;

pub(super) fn machine_status(record: &MachineRecord, now_us: i64) -> &'static str {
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

#[derive(Clone, Debug, Serialize, TS)]
#[ts(rename = "MachineSummary")]
pub(super) struct MachineSummaryDto {
    machine_id: String,
    hostname: String,
    os: Option<String>,
    arch: Option<String>,
    agent_version: Option<String>,
    #[ts(type = r#""online" | "offline" | "revoked""#)]
    pub(crate) status: &'static str,
    is_local: bool,
    last_seen_at: Option<String>,
    created_at: String,
    revoked_at: Option<String>,
    event_count_24h: u64,
    event_count_30d: u64,
    unpriced_events_30d: u64,
    #[ts(type = "number | bigint")]
    cost_nanodollars_30d: u64,
    active_tools: Vec<Tool>,
}

#[derive(Serialize, TS)]
#[ts(export, rename = "MachinesResponse")]
struct MachinesResponseDto {
    machines: Vec<MachineSummaryDto>,
}

pub(super) fn build_machine_summaries(
    state: &HubState,
    now_us: i64,
    catalog: &ConfiguredPrices,
    selected: &BTreeSet<Tool>,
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
        if !selected.is_empty() && !selected.contains(&row.event.tool) {
            continue;
        }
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
        let events = by_machine
            .get(&rec.machine_id)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let pricing = price_events(events, catalog, &empty_cfg);
        let active_tools: Vec<Tool> = tools_by_machine
            .get(&rec.machine_id)
            .map(|set| set.iter().copied().collect())
            .unwrap_or_default();
        out.push(MachineSummaryDto {
            is_local: state.local_machine_id == rec.machine_id,
            event_count_24h: count_24h.get(&rec.machine_id).copied().unwrap_or(0),
            event_count_30d: u64::try_from(events.len()).unwrap_or(u64::MAX),
            unpriced_events_30d: pricing.unpriced_events,
            cost_nanodollars_30d: pricing.total_cost_nanodollars,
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
    let catalog = state.configured_prices();
    match build_machine_summaries(&state, now_us, &catalog, &BTreeSet::new()) {
        Ok(machines) => (StatusCode::OK, Json(MachinesResponseDto { machines })).into_response(),
        Err(resp) => resp,
    }
}
