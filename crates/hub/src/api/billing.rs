use super::bad_request;
use crate::{HubState, error_response, store_err};
use axum::{
    Json,
    extract::{Query, State},
    response::{IntoResponse, Response},
};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use tokonomi_core::accounts::AccountConnection;
use tokonomi_core::billing::{
    Billing, BillingAccount, BillingKind, Payer, TokenDefinition, month_window,
};
use tokonomi_core::model::UsageEvent;
use tokonomi_core::pricing::{ConfiguredPrices, period_roi_bps, price_events};
use tokonomi_hub_store::UsageQueryFilter;
use ts_rs::TS;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BillingQuery {
    month: Option<String>,
}

#[derive(Serialize, TS)]
#[ts(export)]
struct PayerTotals {
    #[ts(type = "number | bigint")]
    tokens: u64,
    unpriced_events: u64,
    actual_spend_nanodollars: Option<String>,
    effective_cost_nanodollars: Option<String>,
    api_value_nanodollars: Option<String>,
    #[ts(type = "number | bigint | null")]
    roi_bps: Option<u64>,
}

#[derive(Serialize, TS)]
#[ts(export)]
struct AccountSummary {
    id: String,
    name: String,
    payer: Payer,
    kind: BillingKind,
    provider: Option<String>,
    connection: Option<AccountConnection>,
    matched_responses: u64,
    unmatched_responses: u64,
    #[ts(type = "number | bigint | null")]
    reported_tokens: Option<u64>,
    #[ts(type = "number | bigint | null")]
    unattributed_tokens: Option<u64>,
    #[ts(type = "number | bigint | null")]
    discrepancy_tokens: Option<u64>,
    #[serde(flatten)]
    totals: PayerTotals,
}

#[derive(Serialize, TS)]
#[ts(export)]
struct BillingResponse {
    month: String,
    accounts: Vec<AccountSummary>,
    personal: PayerTotals,
    employer: PayerTotals,
    #[ts(type = "number | bigint")]
    unassigned_tokens: u64,
    settings: Billing,
}

fn totals<'a>(
    accounts: impl Iterator<Item = &'a BillingAccount>,
    events: &[UsageEvent],
    catalog: &ConfiguredPrices,
    month: &str,
) -> PayerTotals {
    let pricing = price_events(events, catalog, &Default::default());
    let api = (!events.is_empty() && pricing.unpriced_events == 0)
        .then_some(pricing.total_cost_nanodollars);
    let mut actual = Some(0u128);
    let mut effective = Some(0u128);
    let mut configured = false;
    for account in accounts {
        configured = true;
        actual = actual
            .zip(account.actual_spend(month))
            .map(|(a, b)| a.saturating_add(b));
        effective = effective
            .zip(account.effective_cost(month))
            .map(|(a, b)| a.saturating_add(b));
    }
    if !configured {
        actual = None;
        effective = None;
    }
    PayerTotals {
        tokens: events
            .iter()
            .map(|e| e.tokens.total())
            .fold(0, u64::saturating_add),
        unpriced_events: pricing.unpriced_events,
        actual_spend_nanodollars: actual.map(|v| v.to_string()),
        effective_cost_nanodollars: effective.map(|v| v.to_string()),
        api_value_nanodollars: api.map(|v| v.to_string()),
        roi_bps: api.zip(effective).and_then(|(a, c)| period_roi_bps(a, c)),
    }
}

fn reconcile(summary: &mut AccountSummary, settings: &Billing, events: &[UsageEvent], month: &str) {
    for r in settings
        .reports
        .iter()
        .filter(|r| r.month == month && r.account == summary.id)
    {
        let same_provider = |e: &&UsageEvent| e.provider.as_ref() == Some(&r.provider);
        let same_scope = summary.provider.as_ref().is_none_or(|p| p == &r.provider);
        if let Some(hash) = &r.response_hash {
            if same_scope
                && events
                    .iter()
                    .filter(same_provider)
                    .any(|e| e.response_hash.as_ref() == Some(hash))
            {
                summary.matched_responses += 1;
            } else {
                summary.unmatched_responses += 1;
            }
            continue;
        }
        if !same_scope || r.definition != TokenDefinition::Disjoint {
            continue;
        }
        let mut comparable = events.iter().filter(same_provider).peekable();
        if comparable.peek().is_none() {
            continue;
        }
        let local = comparable
            .map(|e| e.tokens.total())
            .fold(0, u64::saturating_add);
        summary.reported_tokens = Some(
            summary
                .reported_tokens
                .unwrap_or_default()
                .saturating_add(r.tokens),
        );
        if r.tokens > local {
            summary.unattributed_tokens = Some(
                summary
                    .unattributed_tokens
                    .unwrap_or_default()
                    .saturating_add(r.tokens - local),
            );
        } else if local > r.tokens {
            summary.discrepancy_tokens = Some(
                summary
                    .discrepancy_tokens
                    .unwrap_or_default()
                    .saturating_add(local - r.tokens),
            );
        }
    }
}

pub(crate) async fn billing_route(
    State(state): State<HubState>,
    Query(query): Query<BillingQuery>,
) -> Response {
    let now = Timestamp::from_microsecond(state.clock.now_us()).unwrap_or(Timestamp::UNIX_EPOCH);
    let current = now.strftime("%Y-%m").to_string();
    let month = query.month.unwrap_or_else(|| current.clone());
    let Some((start, end)) = month_window(&month) else {
        return bad_request("invalid UTC month, expected YYYY-MM");
    };
    let settings = state.with_document(|config| config.billing.clone());
    let catalog = state.configured_prices();
    let events = match state.store.query_usage_events(&UsageQueryFilter {
        since_us: Some(start.as_microsecond()),
        until_us: Some(end.as_microsecond() - 1),
        ..Default::default()
    }) {
        Ok(events) => events,
        Err(e) => return error_response(&store_err(e)),
    };
    let mut assigned = BTreeMap::<&str, Vec<UsageEvent>>::new();
    let mut unassigned_tokens = 0u64;
    for row in events {
        if let Some(id) = settings.account_for(&row.machine_id, &row.event) {
            assigned.entry(id).or_default().push(row.event);
        } else {
            unassigned_tokens = unassigned_tokens.saturating_add(row.event.tokens.total());
        }
    }
    let mut accounts = Vec::new();
    let mut personal = Vec::new();
    let mut employer = Vec::new();
    let local = state.local_store();
    for a in &settings.accounts {
        let events = assigned.remove(a.id.as_str()).unwrap_or_default();
        let connection = if let Some(provider) = a.provider.as_ref() {
            let result = if month == current {
                local.connection_record(&a.id).map(|row| {
                    row.filter(|c| &c.provider == provider && c.scope_id == a.scope_id)
                        .map(|c| c.details)
                })
            } else {
                local.account_observation(
                    &a.id,
                    provider,
                    a.scope_id.as_deref(),
                    start.as_microsecond(),
                    end.as_microsecond(),
                )
            };
            match result {
                Ok(v) => v,
                Err(e) => return error_response(&store_err(e)),
            }
        } else {
            None
        };
        let mut summary = AccountSummary {
            id: a.id.clone(),
            name: a.name.clone(),
            provider: a.provider.clone(),
            kind: a.kind,
            payer: a.payer,
            connection,
            matched_responses: 0,
            unmatched_responses: 0,
            reported_tokens: None,
            unattributed_tokens: None,
            discrepancy_tokens: None,
            totals: totals(std::iter::once(a), &events, &catalog, &month),
        };
        reconcile(&mut summary, &settings, &events, &month);
        accounts.push(summary);
        match a.payer {
            Payer::Personal => personal.extend(events),
            Payer::Employer => employer.extend(events),
        }
    }
    drop(local);
    let payer = |p, events: &[UsageEvent]| {
        totals(
            settings.accounts.iter().filter(|a| a.payer == p),
            events,
            &catalog,
            &month,
        )
    };
    Json(BillingResponse {
        personal: payer(Payer::Personal, &personal),
        employer: payer(Payer::Employer, &employer),
        accounts,
        month,
        unassigned_tokens,
        settings,
    })
    .into_response()
}
