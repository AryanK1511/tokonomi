//! Resolves usage evidence, calendar costs and monthly ROI. See spec/collection.md and spec/config.md.

mod attribution;
mod month;
mod report;

pub use attribution::{Attribution, attribution};
pub use month::{ReportingMonth, monthly_share, reporting_time_zone};
pub use report::{
    BillingReport, Spend, SubscriptionSummary, SubscriptionTotals, monthly_report, spend,
};

pub fn valid_response_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
