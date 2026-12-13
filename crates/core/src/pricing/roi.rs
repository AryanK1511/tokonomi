pub fn compute_roi_bps(api_cost_nanodollars: u64, plan_price_nanodollars: u64) -> Option<u64> {
    if plan_price_nanodollars == 0 {
        return None;
    }
    let numerator = u128::from(api_cost_nanodollars).saturating_mul(10_000);
    let bps = numerator / u128::from(plan_price_nanodollars);
    Some(u64::try_from(bps).unwrap_or(u64::MAX))
}
