use axum::{
    Json,
    extract::{Query, State},
    response::{IntoResponse, Response},
};
use jiff::{Timestamp, tz::TimeZone};
use serde::{Deserialize, Serialize};
use tokonomi_core::billing::{
    BillingReport, ReportingMonth, Spend, SubscriptionTotals, monthly_report, reporting_time_zone,
};
use tokonomi_core::config::TokonomiConfig;
use tokonomi_core::pricing::ConfiguredPrices;
use tokonomi_store::hub::UsageQueryFilter;
use ts_rs::TS;

use super::bad_request;
use crate::{HubState, error_response, store_err};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BillingQuery {
    month: Option<String>,
    time_zone: Option<String>,
}

#[derive(Serialize, TS)]
#[ts(export)]
struct BillingTotals {
    #[ts(type = "number | bigint")]
    tokens: u64,
    unpriced_events: u64,
    effective_cost_nanodollars: Option<String>,
    api_value_nanodollars: Option<String>,
    #[ts(type = "number | bigint | null")]
    roi_bps: Option<u64>,
}

impl From<SubscriptionTotals> for BillingTotals {
    fn from(totals: SubscriptionTotals) -> Self {
        Self {
            tokens: totals.tokens,
            unpriced_events: totals.unpriced_events,
            effective_cost_nanodollars: totals.effective_cost_nanodollars.map(|n| n.to_string()),
            api_value_nanodollars: totals.api_value_nanodollars.map(|n| n.to_string()),
            roi_bps: totals.roi_bps,
        }
    }
}

#[derive(Serialize, TS)]
#[ts(export)]
struct SubscriptionSummary {
    id: String,
    provider: String,
    plan: String,
    include_in_roi: bool,
    #[serde(flatten)]
    totals: BillingTotals,
}

#[derive(Serialize, TS)]
#[ts(export, rename = "Spend")]
pub(super) struct SpendDto {
    actual_spend_nanodollars: Option<String>,
    estimated_api_spend_nanodollars: Option<String>,
    #[ts(type = "number | bigint")]
    unknown_billing_tokens: u64,
    #[ts(type = "number | bigint")]
    unassigned_tokens: u64,
    unpriced_api_events: u64,
}

impl From<Spend> for SpendDto {
    fn from(spend: Spend) -> Self {
        Self {
            actual_spend_nanodollars: spend.actual_spend_nanodollars.map(|n| n.to_string()),
            estimated_api_spend_nanodollars: spend
                .estimated_api_spend_nanodollars
                .map(|n| n.to_string()),
            unknown_billing_tokens: spend.unknown_billing_tokens,
            unassigned_tokens: spend.unassigned_tokens,
            unpriced_api_events: spend.unpriced_api_events,
        }
    }
}

#[derive(Serialize, TS)]
#[ts(export)]
struct BillingResponse {
    month: String,
    time_zone: String,
    is_current_month: bool,
    subscriptions: Vec<SubscriptionSummary>,
    overall: BillingTotals,
    #[serde(flatten)]
    spend: SpendDto,
}

pub(super) fn billing_period(
    config: &TokonomiConfig,
    month: Option<&str>,
    time_zone: Option<&str>,
    now_us: i64,
) -> Result<(ReportingMonth, TimeZone), Response> {
    let zone = reporting_time_zone(config.reporting_time_zone.as_deref(), time_zone)
        .map_err(|e| bad_request(e.message))?;
    let now = Timestamp::from_microsecond(now_us).unwrap_or(Timestamp::UNIX_EPOCH);
    let month = ReportingMonth::new(month, &zone, now).map_err(|e| bad_request(e.message))?;
    Ok((month, zone))
}

pub(super) fn monthly_billing(
    state: &HubState,
    config: &TokonomiConfig,
    catalog: &ConfiguredPrices,
    month: &ReportingMonth,
) -> Result<BillingReport, Response> {
    let rows = state
        .store
        .query_usage_events(&UsageQueryFilter {
            since_us: Some(month.start.as_microsecond()),
            until_us: Some(month.through.as_microsecond().saturating_add(1)),
            ..Default::default()
        })
        .map_err(|e| error_response(&store_err(e)))?;
    Ok(monthly_report(
        config,
        catalog,
        month,
        rows.iter().map(|row| (row.machine_id.as_str(), &row.event)),
    ))
}

pub(crate) async fn billing_route(
    State(state): State<HubState>,
    Query(query): Query<BillingQuery>,
) -> Response {
    let config = state.with_document(Clone::clone);
    let catalog = config.configured_prices(state.price_catalog());
    let (month, zone) = match billing_period(
        &config,
        query.month.as_deref(),
        query.time_zone.as_deref(),
        state.clock.now_us(),
    ) {
        Ok(period) => period,
        Err(response) => return response,
    };
    let report = match monthly_billing(&state, &config, &catalog, &month) {
        Ok(report) => report,
        Err(response) => return response,
    };
    Json(BillingResponse {
        month: month.label,
        time_zone: zone.iana_name().unwrap_or("UTC").to_owned(),
        is_current_month: month.is_current,
        subscriptions: report
            .subscriptions
            .into_iter()
            .map(|summary| SubscriptionSummary {
                id: summary.id,
                provider: summary.provider,
                plan: summary.plan,
                include_in_roi: summary.include_in_roi,
                totals: summary.totals.into(),
            })
            .collect(),
        overall: report.overall.into(),
        spend: report.spend.into(),
    })
    .into_response()
}
