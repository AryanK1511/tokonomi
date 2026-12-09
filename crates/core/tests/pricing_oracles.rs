use std::collections::BTreeMap;
use std::path::Path;

use proptest::prelude::*;
use tokonomi_core::model::{TokenCounts, Tool};
use tokonomi_core::pricing::{
    ModelRates, ModelUsageSummary, PricingConfig, compute_roi_bps, default_price_table,
    format_usd_from_nanodollars, lookup_rates, price_summaries, price_tokens, resolve_model_alias,
};

fn naive_price_tokens_u128(tokens: &TokenCounts, rates: &ModelRates) -> u64 {
    let picodollars: u128 = u128::from(tokens.input_tokens)
        * u128::from(rates.input_micro_per_mtok)
        + u128::from(tokens.output_tokens) * u128::from(rates.output_micro_per_mtok)
        + u128::from(tokens.thinking_tokens) * u128::from(rates.thinking_micro_per_mtok)
        + u128::from(tokens.cache_read_tokens) * u128::from(rates.cache_read_micro_per_mtok)
        + u128::from(tokens.cache_write_5m_tokens)
            * u128::from(rates.cache_write_5m_micro_per_mtok)
        + u128::from(tokens.cache_write_1h_tokens)
            * u128::from(rates.cache_write_1h_micro_per_mtok);
    let rounded = (picodollars + 500) / 1_000;
    u64::try_from(rounded).unwrap_or(u64::MAX)
}

// Covers: INV-4 R-PR-1
#[test]
fn pricing_source_contains_zero_floating_point_types_and_computes_exact_nanodollars()
-> Result<(), Box<dyn std::error::Error>> {
    let src_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/pricing.rs");
    let src = std::fs::read_to_string(&src_path)?;
    for forbidden in ["f32", "f64", "as f32", "as f64"] {
        assert!(
            !src.contains(forbidden),
            "pricing.rs must not use floating-point token `{forbidden}`"
        );
    }

    let rates = ModelRates {
        cache_read_micro_per_mtok: 312_500,
        ..ModelRates::default()
    };
    let one_tok = TokenCounts {
        cache_read_tokens: 1,
        ..TokenCounts::default()
    };
    let two_tok = TokenCounts {
        cache_read_tokens: 2,
        ..TokenCounts::default()
    };
    assert_eq!(price_tokens(&one_tok, &rates), 313);
    assert_eq!(price_tokens(&two_tok, &rates), 625);
    assert_eq!(format_usd_from_nanodollars(1_234_567_890), "$1.23");
    Ok(())
}

// Covers: INV-4 R-PR-1
proptest! {
    #[test]
    fn price_tokens_matches_u128_differential_oracle(
        i in 0u64..10_000_000,
        o in 0u64..10_000_000,
        th in 0u64..10_000_000,
        cr in 0u64..10_000_000,
        cw5 in 0u64..10_000_000,
        cw1 in 0u64..10_000_000,
        ri in 0u64..100_000_000,
        ro in 0u64..100_000_000,
        rth in 0u64..100_000_000,
        rcr in 0u64..100_000_000,
        rcw5 in 0u64..100_000_000,
        rcw1 in 0u64..100_000_000,
    ) {
        let tokens = TokenCounts {
            input_tokens: i,
            output_tokens: o,
            thinking_tokens: th,
            cache_read_tokens: cr,
            cache_write_5m_tokens: cw5,
            cache_write_1h_tokens: cw1,
        };
        let rates = ModelRates {
            input_micro_per_mtok: ri,
            output_micro_per_mtok: ro,
            thinking_micro_per_mtok: rth,
            cache_read_micro_per_mtok: rcr,
            cache_write_5m_micro_per_mtok: rcw5,
            cache_write_1h_micro_per_mtok: rcw1,
        };
        prop_assert_eq!(price_tokens(&tokens, &rates), naive_price_tokens_u128(&tokens, &rates));
    }
}

// Covers: R-PR-2
#[test]
fn alias_resolution_cycle_safety_and_rate_override_precedence() {
    let mut aliases = BTreeMap::new();
    aliases.insert("my-fast-model".to_owned(), "mid-alias".to_owned());
    aliases.insert("mid-alias".to_owned(), "claude-sonnet-4-6".to_owned());
    aliases.insert("cyc-a".to_owned(), "cyc-b".to_owned());
    aliases.insert("cyc-b".to_owned(), "cyc-a".to_owned());

    assert_eq!(
        resolve_model_alias("my-fast-model", &aliases),
        "claude-sonnet-4-6"
    );
    let resolved_cycle = resolve_model_alias("cyc-a", &aliases);
    assert!(resolved_cycle == "cyc-a" || resolved_cycle == "cyc-b");

    let defaults = default_price_table();
    assert!(!defaults.is_empty());

    let override_rate = ModelRates {
        input_micro_per_mtok: 9_999_000,
        output_micro_per_mtok: 19_999_000,
        ..ModelRates::default()
    };
    let mut cfg = PricingConfig {
        aliases,
        ..PricingConfig::default()
    };
    cfg.rate_overrides
        .insert("claude-sonnet-4-6".to_owned(), override_rate);

    assert_eq!(lookup_rates("my-fast-model", &cfg), Some(override_rate));
}

// Covers: R-PR-3
#[test]
fn unpriced_models_are_reported_without_failing_query() {
    let mut cfg = PricingConfig::default();
    cfg.rate_overrides.insert(
        "known-model".to_owned(),
        ModelRates {
            input_micro_per_mtok: 1_000_000,
            ..ModelRates::default()
        },
    );

    let summaries = vec![
        ModelUsageSummary {
            tool: Tool::ClaudeCode,
            model: "known-model".to_owned(),
            tokens: TokenCounts {
                input_tokens: 1_000,
                ..TokenCounts::default()
            },
            event_count: 2,
        },
        ModelUsageSummary {
            tool: Tool::Codex,
            model: "mystery-model-99".to_owned(),
            tokens: TokenCounts {
                input_tokens: 5_000,
                ..TokenCounts::default()
            },
            event_count: 3,
        },
    ];

    let report = price_summaries(&summaries, &cfg);
    assert_eq!(report.total_cost_nanodollars, 1_000_000);
    assert_eq!(report.unpriced_events, 3);
    assert!(report.unpriced_models.contains("mystery-model-99"));
}

// Covers: R-PR-4
proptest! {
    #[test]
    fn roi_bps_integer_calculation_and_zero_plan_none(
        cost in 0u64..1_000_000_000_000,
        plan in 1u64..1_000_000_000_000,
    ) {
        prop_assert_eq!(compute_roi_bps(cost, 0), None);
        let expected = u64::try_from((u128::from(cost) * 10_000) / u128::from(plan))
            .unwrap_or(u64::MAX);
        prop_assert_eq!(compute_roi_bps(cost, plan), Some(expected));
    }
}

// Covers: R-PR-5
#[test]
fn pricing_on_read_sums_raw_tokens_per_model_before_pricing_and_reprices_on_config_change() {
    let summaries = vec![
        ModelUsageSummary {
            tool: Tool::Antigravity,
            model: "custom-gemini".to_owned(),
            tokens: TokenCounts {
                cache_read_tokens: 1,
                ..TokenCounts::default()
            },
            event_count: 1,
        },
        ModelUsageSummary {
            tool: Tool::Antigravity,
            model: "custom-gemini".to_owned(),
            tokens: TokenCounts {
                cache_read_tokens: 1,
                ..TokenCounts::default()
            },
            event_count: 1,
        },
    ];

    let mut cfg1 = PricingConfig::default();
    cfg1.rate_overrides.insert(
        "custom-gemini".to_owned(),
        ModelRates {
            cache_read_micro_per_mtok: 312_500,
            ..ModelRates::default()
        },
    );
    let r1 = price_summaries(&summaries, &cfg1);
    assert_eq!(r1.total_cost_nanodollars, 625);

    let mut cfg2 = PricingConfig::default();
    cfg2.rate_overrides.insert(
        "custom-gemini".to_owned(),
        ModelRates {
            cache_read_micro_per_mtok: 1_000_000,
            ..ModelRates::default()
        },
    );
    let r2 = price_summaries(&summaries, &cfg2);
    assert_eq!(r2.total_cost_nanodollars, 2_000);
}
