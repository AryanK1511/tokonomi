use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize, TS)]
#[ts(export)]
pub struct PlanEntry {
    pub provider: String,
    pub plan: String,
    pub monthly_nanodollars: u64,
}

pub(super) fn catalog_price(provider: &str, plan: &str) -> Option<u64> {
    bundled_plan_catalog()
        .into_iter()
        .find(|p| p.provider == provider && p.plan == plan)
        .map(|p| p.monthly_nanodollars)
}

pub fn bundled_plan_catalog() -> Vec<PlanEntry> {
    serde_json::from_str(include_str!("../bundled_plans.json")).unwrap_or_default()
}
