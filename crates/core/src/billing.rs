//! Reporting periods and recorded charges. See spec/collection.md.
mod month;
pub use month::{ReportingMonth, reporting_time_zone};

use crate::model::UsageEvent;

pub fn reported_charges<'a>(events: impl IntoIterator<Item = &'a UsageEvent>) -> Option<u128> {
    events
        .into_iter()
        .filter_map(|event| event.actual_spend_nanodollars)
        .map(u128::from)
        .reduce(u128::saturating_add)
}

pub fn valid_response_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
