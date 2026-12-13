use crate::model::TokenCounts;

use super::rates::{ModelRates, RateCard, TierMode};

pub const LONG_CONTEXT_THRESHOLD_TOKENS: u64 = 200_000;

fn rates_picodollars(tokens: &TokenCounts, rates: &ModelRates) -> u128 {
    u128::from(tokens.input_tokens)
        .saturating_mul(u128::from(rates.input_micro_per_mtok))
        .saturating_add(
            u128::from(tokens.output_tokens)
                .saturating_mul(u128::from(rates.output_micro_per_mtok)),
        )
        .saturating_add(
            u128::from(tokens.thinking_tokens)
                .saturating_mul(u128::from(rates.thinking_micro_per_mtok)),
        )
        .saturating_add(
            u128::from(tokens.cache_read_tokens)
                .saturating_mul(u128::from(rates.cache_read_micro_per_mtok)),
        )
        .saturating_add(
            u128::from(tokens.cache_write_5m_tokens)
                .saturating_mul(u128::from(rates.cache_write_5m_micro_per_mtok)),
        )
        .saturating_add(
            u128::from(tokens.cache_write_1h_tokens)
                .saturating_mul(u128::from(rates.cache_write_1h_micro_per_mtok)),
        )
}

pub(super) fn event_picodollars(tokens: &TokenCounts, card: &RateCard) -> u128 {
    let Some(high) = card.above_200k else {
        return rates_picodollars(tokens, &card.base);
    };
    match card.tier_mode {
        TierMode::WholeRequest => {
            let prompt_tokens = tokens
                .input_tokens
                .saturating_add(tokens.cache_read_tokens)
                .saturating_add(tokens.cache_write_5m_tokens)
                .saturating_add(tokens.cache_write_1h_tokens);
            if prompt_tokens > LONG_CONTEXT_THRESHOLD_TOKENS {
                rates_picodollars(tokens, &high)
            } else {
                rates_picodollars(tokens, &card.base)
            }
        }
        TierMode::Marginal => {
            let split = |n: u64, base_r: u64, high_r: u64| -> u128 {
                let lo = n.min(LONG_CONTEXT_THRESHOLD_TOKENS);
                let hi = n.saturating_sub(LONG_CONTEXT_THRESHOLD_TOKENS);
                u128::from(lo)
                    .saturating_mul(u128::from(base_r))
                    .saturating_add(u128::from(hi).saturating_mul(u128::from(high_r)))
            };
            split(
                tokens.input_tokens,
                card.base.input_micro_per_mtok,
                high.input_micro_per_mtok,
            )
            .saturating_add(split(
                tokens.output_tokens,
                card.base.output_micro_per_mtok,
                high.output_micro_per_mtok,
            ))
            .saturating_add(split(
                tokens.thinking_tokens,
                card.base.thinking_micro_per_mtok,
                high.thinking_micro_per_mtok,
            ))
            .saturating_add(split(
                tokens.cache_read_tokens,
                card.base.cache_read_micro_per_mtok,
                high.cache_read_micro_per_mtok,
            ))
            .saturating_add(split(
                tokens.cache_write_5m_tokens,
                card.base.cache_write_5m_micro_per_mtok,
                high.cache_write_5m_micro_per_mtok,
            ))
            .saturating_add(split(
                tokens.cache_write_1h_tokens,
                card.base.cache_write_1h_micro_per_mtok,
                high.cache_write_1h_micro_per_mtok,
            ))
        }
    }
}

pub(super) fn round_picodollars_to_nanodollars(picodollars: u128) -> u64 {
    let rounded = picodollars.saturating_add(500) / 1_000;
    u64::try_from(rounded).unwrap_or(u64::MAX)
}

pub fn price_tokens(tokens: &TokenCounts, rates: &ModelRates) -> u64 {
    round_picodollars_to_nanodollars(rates_picodollars(tokens, rates))
}

pub fn format_usd_from_nanodollars(nanodollars: u64) -> String {
    let total_cents = u128::from(nanodollars).saturating_add(5_000_000) / 10_000_000;
    let dollars = total_cents / 100;
    let cents = total_cents % 100;
    format!("${dollars}.{cents:02}")
}
