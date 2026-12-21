use crate::{HubState, error_response, store_err};
use axum::{
    Json,
    extract::State,
    response::{IntoResponse, Response},
};

#[derive(serde::Serialize, ts_rs::TS)]
#[ts(export)]
struct PlanCycle {
    tool: String,
    minutes: i64,
    observed: i64,
    resets: i64,
    used_bps: i64,
    peak_bps: i64,
}

pub(crate) async fn plan_usage(State(state): State<HubState>) -> Response {
    match state.store.plan_usage(state.clock.now_us() / 1_000_000) {
        Ok(rows) => Json(
            rows.into_iter()
                .map(|(s, peak)| PlanCycle {
                    tool: s.tool,
                    minutes: s.minutes,
                    observed: s.observed,
                    resets: s.resets,
                    used_bps: s.used_bps,
                    peak_bps: peak,
                })
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(e) => error_response(&store_err(e)),
    }
}
