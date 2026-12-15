use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::extract::{RawQuery, State};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use tokonomi_core::model::{Tool, UsageEvent};
use tokonomi_core::pricing::{ConfiguredPrices, grouped_prices, price_events};
use tokonomi_store::hub::{HubUsageEvent, MachineRecord};
use ts_rs::TS;

use super::{activity::Activity, format_ts_us};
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
    event_count: u64,
    unpriced_events: u64,
    #[ts(type = "number | bigint")]
    total_tokens: u64,
    #[ts(type = "number | bigint")]
    cost_nanodollars: u64,
    active_tools: Vec<Tool>,
    #[ts(optional)]
    unresolved_repairs: Option<Vec<Tool>>,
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
    rows: &[HubUsageEvent],
    total_cost: u64,
) -> Result<Vec<MachineSummaryDto>, Response> {
    let records = state
        .store
        .list_machine_records()
        .map_err(|e| error_response(&store_err(e)))?;
    let mut by_machine: BTreeMap<&str, Vec<&UsageEvent>> = BTreeMap::new();
    for row in rows {
        by_machine
            .entry(&row.machine_id)
            .or_default()
            .push(&row.event);
    }
    let prices = grouped_prices(
        by_machine
            .iter()
            .map(|(id, events)| (id, events.iter().copied())),
        catalog,
        total_cost,
    );
    let inventory = state
        .store
        .inventory(None)
        .map_err(|e| error_response(&store_err(e)))?;
    let mut out = Vec::with_capacity(records.len());
    for rec in records {
        let status = machine_status(&rec, now_us);
        let events = by_machine
            .get(rec.machine_id.as_str())
            .map(Vec::as_slice)
            .unwrap_or_default();
        let pricing = prices.get(rec.machine_id.as_str());
        let active_tools: BTreeSet<Tool> = events.iter().map(|e| e.tool).collect();
        out.push(MachineSummaryDto {
            unresolved_repairs: Some(
                inventory
                    .iter()
                    .filter(|(id, item)| {
                        id == &rec.machine_id
                            && item.error
                                == Some(
                                    tokonomi_core::inventory::IntegrationError::UnresolvedRepair,
                                )
                    })
                    .map(|(_, item)| item.id)
                    .collect(),
            ),
            is_local: state.local_machine_id == rec.machine_id,
            event_count: u64::try_from(events.len()).unwrap_or(u64::MAX),
            unpriced_events: pricing.map_or(0, |v| v.unpriced_events),
            cost_nanodollars: pricing.map_or(0, |v| v.total_nanodollars),
            total_tokens: events
                .iter()
                .map(|e| e.tokens.total())
                .fold(0, u64::saturating_add),
            active_tools: active_tools.into_iter().collect(),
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

pub(crate) async fn machines_route(
    State(state): State<HubState>,
    RawQuery(raw): RawQuery,
) -> Result<impl IntoResponse, Response> {
    let (scope, rows) = Activity::load(&state, raw.as_deref(), &[])?;
    let catalog = state.configured_prices(&scope.config);
    let cost = price_events(rows.iter().map(|r| &r.event), &catalog).total_cost_nanodollars;
    let machines = build_machine_summaries(&state, scope.now_us, &catalog, &rows, cost)?;
    Ok(Json(MachinesResponseDto { machines }))
}
