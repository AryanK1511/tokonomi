use crate::model::TokenCounts;

use super::rates::{ModelRates, RateCard, TierMode};

pub const LONG_CONTEXT_THRESHOLD_TOKENS: u64 = 200_000;

pub(super) const BUCKETS: [&str; 6] = [
    "input_tokens",
    "output_tokens",
    "thinking_tokens",
    "cache_read_tokens",
    "cache_write_5m_tokens",
    "cache_write_1h_tokens",
];

pub(super) fn counts(t: &TokenCounts) -> [u64; 6] {
    [
        t.input_tokens,
        t.output_tokens,
        t.thinking_tokens,
        t.cache_read_tokens,
        t.cache_write_5m_tokens,
        t.cache_write_1h_tokens,
    ]
}

pub(super) fn tiers(t: &TokenCounts, card: &RateCard) -> [(&'static str, [u64; 6], ModelRates); 2] {
    let all = counts(t);
    let prompt = [all[0], all[3], all[4], all[5]]
        .into_iter()
        .fold(0u64, u64::saturating_add);
    let upper = match (card.above_200k, card.tier_mode) {
        (Some(_), TierMode::Marginal) => {
            all.map(|n| n.saturating_sub(LONG_CONTEXT_THRESHOLD_TOKENS))
        }
        (Some(_), TierMode::WholeRequest) if prompt > LONG_CONTEXT_THRESHOLD_TOKENS => all,
        _ => [0; 6],
    };
    let base = std::array::from_fn(|i| all[i] - upper[i]);
    [
        ("base", base, card.base),
        ("above_200k", upper, card.above_200k.unwrap_or_default()),
    ]
}

fn rates_picodollars(tokens: &TokenCounts, rates: &ModelRates) -> u128 {
    counts(tokens)
        .into_iter()
        .zip(rates.values())
        .filter(|(_, price)| *price != super::rates::MISSING)
        .map(|(n, price)| u128::from(n) * u128::from(price))
        .fold(0, u128::saturating_add)
}

pub(crate) fn round_picodollars_to_nanodollars(picodollars: u128) -> u64 {
    let rounded = picodollars.saturating_add(500) / 1_000;
    u64::try_from(rounded).unwrap_or(u64::MAX)
}

pub fn price_tokens(tokens: &TokenCounts, rates: &ModelRates) -> u64 {
    round_picodollars_to_nanodollars(rates_picodollars(tokens, rates))
}

pub fn format_usd_from_nanodollars(nanodollars: u128) -> String {
    let total_cents = nanodollars.saturating_add(5_000_000) / 10_000_000;
    let dollars = total_cents / 100;
    let cents = total_cents % 100;
    format!("${dollars}.{cents:02}")
}
