use std::collections::BTreeMap;
use std::path::Path;

use jiff::Timestamp;
use proptest::prelude::*;
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent, compute_event_id};
use tokonomi_core::pricing::{
    CatalogParseError, LONG_CONTEXT_THRESHOLD_TOKENS, ModelRates, PriceCatalog, RateCard, TierMode,
    format_usd_from_nanodollars, lookup_rate_card, merge_source_catalogs, parse_litellm_catalog,
    parse_models_dev_catalog, price_events, price_tokens,
};

fn ts(secs: i64) -> Timestamp {
    Timestamp::from_second(secs).unwrap_or(Timestamp::UNIX_EPOCH)
}

fn make_event(tool: Tool, model: &str, key: &str, tokens: TokenCounts) -> UsageEvent {
    UsageEvent {
        provider: None,
        billing_observed_us: None,
        actual_spend_nanodollars: None,
        response_hash: None,
        event_id: compute_event_id(tool, "sess-1", key),
        tool,
        model: model.to_owned(),
        session_id: "sess-1".to_owned(),
        is_subagent: false,
        subagent_id: None,
        project: None,
        parent_session_id: None,
        timestamp: ts(1_765_000_000),
        tokens,
    }
}

fn naive_picodollars(tokens: &TokenCounts, rates: &ModelRates) -> u128 {
    u128::from(tokens.input_tokens) * u128::from(rates.input_micro_per_mtok)
        + u128::from(tokens.output_tokens) * u128::from(rates.output_micro_per_mtok)
        + u128::from(tokens.thinking_tokens) * u128::from(rates.thinking_micro_per_mtok)
        + u128::from(tokens.cache_read_tokens) * u128::from(rates.cache_read_micro_per_mtok)
        + u128::from(tokens.cache_write_5m_tokens) * u128::from(rates.cache_write_5m_micro_per_mtok)
        + u128::from(tokens.cache_write_1h_tokens) * u128::from(rates.cache_write_1h_micro_per_mtok)
}

fn naive_price_tokens_u128(tokens: &TokenCounts, rates: &ModelRates) -> u64 {
    let rounded = (naive_picodollars(tokens, rates) + 500) / 1_000;
    u64::try_from(rounded).unwrap_or(u64::MAX)
}

fn naive_event_picodollars(tokens: &TokenCounts, card: &RateCard) -> u128 {
    let Some(high) = card.above_200k else {
        return naive_picodollars(tokens, &card.base);
    };
    match card.tier_mode {
        TierMode::WholeRequest => {
            let prompt_tokens = tokens
                .input_tokens
                .saturating_add(tokens.cache_read_tokens)
                .saturating_add(tokens.cache_write_5m_tokens)
                .saturating_add(tokens.cache_write_1h_tokens);
            if prompt_tokens > LONG_CONTEXT_THRESHOLD_TOKENS {
                naive_picodollars(tokens, &high)
            } else {
                naive_picodollars(tokens, &card.base)
            }
        }
        TierMode::Marginal => {
            let split = |n: u64, base_r: u64, high_r: u64| -> u128 {
                let lo = n.min(LONG_CONTEXT_THRESHOLD_TOKENS);
                let hi = n.saturating_sub(LONG_CONTEXT_THRESHOLD_TOKENS);
                u128::from(lo) * u128::from(base_r) + u128::from(hi) * u128::from(high_r)
            };
            split(
                tokens.input_tokens,
                card.base.input_micro_per_mtok,
                high.input_micro_per_mtok,
            ) + split(
                tokens.output_tokens,
                card.base.output_micro_per_mtok,
                high.output_micro_per_mtok,
            ) + split(
                tokens.thinking_tokens,
                card.base.thinking_micro_per_mtok,
                high.thinking_micro_per_mtok,
            ) + split(
                tokens.cache_read_tokens,
                card.base.cache_read_micro_per_mtok,
                high.cache_read_micro_per_mtok,
            ) + split(
                tokens.cache_write_5m_tokens,
                card.base.cache_write_5m_micro_per_mtok,
                high.cache_write_5m_micro_per_mtok,
            ) + split(
                tokens.cache_write_1h_tokens,
                card.base.cache_write_1h_micro_per_mtok,
                high.cache_write_1h_micro_per_mtok,
            )
        }
    }
}

// Covers: INV-4 R-PR-1 R-PR-6
#[test]
fn pricing_source_contains_zero_floating_point_types_and_computes_exact_nanodollars()
-> Result<(), Box<dyn std::error::Error>> {
    let pricing_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/pricing");
    for entry in std::fs::read_dir(&pricing_dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "rs") {
            let src = std::fs::read_to_string(&path)?;
            let prod = src.split("#[cfg(test)]").next().unwrap_or("");
            for forbidden in ["f32", "f64", "as f32", "as f64"] {
                assert!(
                    !prod.contains(forbidden),
                    "{} must not use floating-point token `{forbidden}`",
                    path.display()
                );
            }
        }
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

// Covers: R-PR-3
#[test]
fn unpriced_models_are_reported_without_failing_query() {
    let mut models = BTreeMap::new();
    models.insert(
        "known-model".to_owned(),
        RateCard {
            base: ModelRates {
                input_micro_per_mtok: 1_000_000,
                ..ModelRates::default()
            },
            above_200k: None,
            tier_mode: TierMode::WholeRequest,
        },
    );
    let catalog = PriceCatalog {
        generated_at: ts(1_765_000_000),
        models,
    };
    let events = vec![
        make_event(
            Tool::ClaudeCode,
            "known-model",
            "k1",
            TokenCounts {
                input_tokens: 1_000,
                ..TokenCounts::default()
            },
        ),
        make_event(
            Tool::Codex,
            "gpt-6.2-sol",
            "k2",
            TokenCounts {
                input_tokens: 2_000,
                ..TokenCounts::default()
            },
        ),
        make_event(
            Tool::Codex,
            "gpt-6.2-sol",
            "k3",
            TokenCounts {
                input_tokens: 3_000,
                ..TokenCounts::default()
            },
        ),
    ];

    let report = price_events(&events, &catalog);
    assert_eq!(report.total_cost_nanodollars, 1_000_000);
    assert_eq!(report.unpriced_events, 2);
    assert!(report.unpriced_models.contains("gpt-6.2-sol"));
    assert_eq!(report.cost_by_tool.get(&Tool::Codex), Some(&0));
}

// Covers: R-PR-5
#[test]
fn per_event_long_context_tiering_whole_request_marginal_and_picodollar_accumulation() {
    let sonnet_card = RateCard {
        base: ModelRates {
            input_micro_per_mtok: 3_000_000,
            output_micro_per_mtok: 15_000_000,
            thinking_micro_per_mtok: 15_000_000,
            cache_read_micro_per_mtok: 300_000,
            cache_write_5m_micro_per_mtok: 3_750_000,
            cache_write_1h_micro_per_mtok: 6_000_000,
        },
        above_200k: Some(ModelRates {
            input_micro_per_mtok: 6_000_000,
            output_micro_per_mtok: 22_500_000,
            thinking_micro_per_mtok: 22_500_000,
            cache_read_micro_per_mtok: 600_000,
            cache_write_5m_micro_per_mtok: 7_500_000,
            cache_write_1h_micro_per_mtok: 12_000_000,
        }),
        tier_mode: TierMode::WholeRequest,
    };
    let marginal_card = RateCard {
        base: ModelRates {
            input_micro_per_mtok: 1_000_000,
            output_micro_per_mtok: 4_000_000,
            ..ModelRates::default()
        },
        above_200k: Some(ModelRates {
            input_micro_per_mtok: 2_000_000,
            output_micro_per_mtok: 8_000_000,
            ..ModelRates::default()
        }),
        tier_mode: TierMode::Marginal,
    };
    let mut models = BTreeMap::new();
    models.insert("claude-sonnet-4-6".to_owned(), sonnet_card);
    models.insert("tiered-marginal".to_owned(), marginal_card);
    models.insert(
        "custom-gemini".to_owned(),
        RateCard {
            base: ModelRates {
                cache_read_micro_per_mtok: 312_500,
                ..ModelRates::default()
            },
            above_200k: None,
            tier_mode: TierMode::WholeRequest,
        },
    );
    let catalog1 = PriceCatalog {
        generated_at: ts(1_765_000_000),
        models,
    };

    let whole_events = vec![
        make_event(
            Tool::ClaudeCode,
            "claude-sonnet-4-6",
            "at-200k",
            TokenCounts {
                input_tokens: 100_000,
                cache_read_tokens: 100_000,
                output_tokens: 1_000,
                ..TokenCounts::default()
            },
        ),
        make_event(
            Tool::ClaudeCode,
            "claude-sonnet-4-6",
            "above-200k",
            TokenCounts {
                input_tokens: 100_001,
                cache_read_tokens: 100_000,
                output_tokens: 1_000,
                ..TokenCounts::default()
            },
        ),
    ];
    let rep_whole = price_events(&whole_events, &catalog1);
    assert_eq!(rep_whole.total_cost_nanodollars, 1_027_506_000);

    let marginal_events = vec![make_event(
        Tool::Codex,
        "tiered-marginal",
        "m1",
        TokenCounts {
            input_tokens: 250_000,
            output_tokens: 10_000,
            ..TokenCounts::default()
        },
    )];
    let rep_marginal = price_events(&marginal_events, &catalog1);
    assert_eq!(rep_marginal.total_cost_nanodollars, 340_000_000);

    let rounding_events = vec![
        make_event(
            Tool::Antigravity,
            "custom-gemini",
            "r1",
            TokenCounts {
                cache_read_tokens: 1,
                ..TokenCounts::default()
            },
        ),
        make_event(
            Tool::Antigravity,
            "custom-gemini",
            "r2",
            TokenCounts {
                cache_read_tokens: 1,
                ..TokenCounts::default()
            },
        ),
    ];
    let rep_r1 = price_events(&rounding_events, &catalog1);
    assert_eq!(rep_r1.total_cost_nanodollars, 625);

    let mut catalog2 = catalog1;
    if let Some(card) = catalog2.models.get_mut("custom-gemini") {
        card.base.cache_read_micro_per_mtok = 1_000_000;
    }
    let rep_r2 = price_events(&rounding_events, &catalog2);
    assert_eq!(rep_r2.total_cost_nanodollars, 2_000);
}

// Covers: R-PR-5
proptest! {
    #[test]
    fn per_event_tiered_pricing_matches_picodollar_reference_oracle(
        in1 in 0u64..400_000,
        cr1 in 0u64..200_000,
        out1 in 0u64..250_000,
        in2 in 0u64..400_000,
        cr2 in 0u64..200_000,
        out2 in 0u64..250_000,
        whole_request in any::<bool>(),
    ) {
        let card = RateCard {
            base: ModelRates {
                input_micro_per_mtok: 3_000_000,
                output_micro_per_mtok: 15_000_000,
                thinking_micro_per_mtok: 15_000_000,
                cache_read_micro_per_mtok: 300_000,
                cache_write_5m_micro_per_mtok: 3_750_000,
                cache_write_1h_micro_per_mtok: 6_000_000,
            },
            above_200k: Some(ModelRates {
                input_micro_per_mtok: 6_000_000,
                output_micro_per_mtok: 22_500_000,
                thinking_micro_per_mtok: 22_500_000,
                cache_read_micro_per_mtok: 600_000,
                cache_write_5m_micro_per_mtok: 7_500_000,
                cache_write_1h_micro_per_mtok: 12_000_000,
            }),
            tier_mode: if whole_request {
                TierMode::WholeRequest
            } else {
                TierMode::Marginal
            },
        };
        let mut models = BTreeMap::new();
        models.insert("test-model".to_owned(), card);
        let catalog = PriceCatalog {
            generated_at: ts(1_765_000_000),
            models,
        };
        let t1 = TokenCounts {
            input_tokens: in1,
            cache_read_tokens: cr1,
            output_tokens: out1,
            ..TokenCounts::default()
        };
        let t2 = TokenCounts {
            input_tokens: in2,
            cache_read_tokens: cr2,
            output_tokens: out2,
            ..TokenCounts::default()
        };
        let events = vec![
            make_event(Tool::ClaudeCode, "test-model", "e1", t1),
            make_event(Tool::ClaudeCode, "test-model", "e2", t2),
        ];
        let expected_picos = naive_event_picodollars(&t1, &card) + naive_event_picodollars(&t2, &card);
        let expected = u64::try_from((expected_picos + 500) / 1_000).unwrap_or(u64::MAX);
        let report = price_events(&events, &catalog);
        prop_assert_eq!(report.total_cost_nanodollars, expected);
    }
}

// Covers: R-PR-6
#[test]
fn parses_litellm_and_models_dev_catalogs_with_integer_math_and_explicit_cache_rates()
-> Result<(), Box<dyn std::error::Error>> {
    let litellm_json = r#"{
        "sample_spec": { "max_tokens": 4096 },
        "text-embedding-3-small": { "input_cost_per_token": 2e-8 },
        "bad-negative": { "input_cost_per_token": -0.000001, "output_cost_per_token": 0.000002 },
        "claude-sonnet-4-6": {
            "litellm_provider": "anthropic",
            "input_cost_per_token": 3e-6,
            "output_cost_per_token": 0.000015,
            "cache_read_input_token_cost": 3e-7,
            "cache_creation_input_token_cost": 3.75e-6,
            "cache_creation_input_token_cost_above_1hr": 6e-6,
            "cache_read_input_token_cost_above_200k_tokens": 6e-7,
            "cache_creation_input_token_cost_above_200k_tokens": 7.5e-6,
            "cache_creation_input_token_cost_above_1hr_above_200k_tokens": 12e-6,
            "input_cost_per_token_above_200k_tokens": 6e-6,
            "output_cost_per_token_above_200k_tokens": 0.0000225
        },
        "gpt-5-codex": {
            "litellm_provider": "openai",
            "cache_read_input_token_cost": 1.25e-7,
            "cache_creation_input_token_cost": 1.25e-6,
            "cache_creation_input_token_cost_above_1hr": 1.25e-6,
            "input_cost_per_token": 0.00000125,
            "output_cost_per_token": 0.00001
        },
        "gemini-3-pro": {
            "litellm_provider": "gemini",
            "cache_read_input_token_cost": 1.25e-7,
            "cache_creation_input_token_cost": 1.25e-6,
            "cache_creation_input_token_cost_above_1hr": 1.25e-6,
            "input_cost_per_token": 0.00000125,
            "output_cost_per_token": 0.00001
        }
    }"#;

    let litellm = parse_litellm_catalog(litellm_json, ts(1_765_000_000))?;
    assert!(!litellm.models.contains_key("sample_spec"));
    assert!(!litellm.models.contains_key("text-embedding-3-small"));
    assert!(!litellm.models.contains_key("bad-negative"));

    let sonnet = litellm
        .models
        .get("claude-sonnet-4-6")
        .ok_or("missing claude-sonnet-4-6")?;
    assert_eq!(sonnet.base.input_micro_per_mtok, 3_000_000);
    assert_eq!(sonnet.base.output_micro_per_mtok, 15_000_000);
    assert_eq!(sonnet.base.thinking_micro_per_mtok, 15_000_000);
    assert_eq!(sonnet.base.cache_read_micro_per_mtok, 300_000);
    assert_eq!(sonnet.base.cache_write_5m_micro_per_mtok, 3_750_000);
    assert_eq!(sonnet.base.cache_write_1h_micro_per_mtok, 6_000_000);
    assert_eq!(sonnet.tier_mode, TierMode::WholeRequest);
    let sonnet_hi = sonnet.above_200k.ok_or("missing sonnet above_200k")?;
    assert_eq!(sonnet_hi.input_micro_per_mtok, 6_000_000);
    assert_eq!(sonnet_hi.output_micro_per_mtok, 22_500_000);
    assert_eq!(sonnet_hi.thinking_micro_per_mtok, 22_500_000);
    assert_eq!(sonnet_hi.cache_read_micro_per_mtok, 600_000);
    assert_eq!(sonnet_hi.cache_write_5m_micro_per_mtok, 7_500_000);
    assert_eq!(sonnet_hi.cache_write_1h_micro_per_mtok, 12_000_000);

    let codex = litellm
        .models
        .get("gpt-5-codex")
        .ok_or("missing gpt-5-codex")?;
    assert_eq!(codex.base.input_micro_per_mtok, 1_250_000);
    assert_eq!(codex.base.output_micro_per_mtok, 10_000_000);
    assert_eq!(codex.base.thinking_micro_per_mtok, 10_000_000);
    assert_eq!(codex.base.cache_read_micro_per_mtok, 125_000);
    assert_eq!(codex.base.cache_write_5m_micro_per_mtok, 1_250_000);
    assert_eq!(codex.base.cache_write_1h_micro_per_mtok, 1_250_000);

    let gemini = litellm
        .models
        .get("gemini-3-pro")
        .ok_or("missing gemini-3-pro")?;
    assert_eq!(gemini.base.cache_read_micro_per_mtok, 125_000);
    assert_eq!(gemini.base.cache_write_5m_micro_per_mtok, 1_250_000);
    assert_eq!(gemini.base.cache_write_1h_micro_per_mtok, 1_250_000);
    assert_eq!(gemini.tier_mode, TierMode::WholeRequest);

    let models_dev_json = r#"{
        "anthropic": {
            "models": {
                "claude-sonnet-5-5": {
                    "cost": {
                        "input": 3,
                        "output": 15,
                        "cache_read": 0.3,
                        "cache_write": 3.75,
                        "cache_write_1h": 6
                    }
                },
                "invalid-entry": {
                    "cost": { "input": 1.0 }
                }
            }
        },
        "google": {
            "models": {
                "gemini-4-neon": {
                    "cost": {
                        "input": 1.25,
                        "cache_read": 0.125,
                        "cache_write": 1.25,
                        "cache_write_1h": 1.25,
                        "output": 10
                    }
                }
            }
        }
    }"#;
    let mdev = parse_models_dev_catalog(models_dev_json, ts(1_765_000_000))?;
    assert!(!mdev.models.contains_key("invalid-entry"));
    let s55 = mdev
        .models
        .get("claude-sonnet-5-5")
        .ok_or("missing claude-sonnet-5-5")?;
    assert_eq!(s55.base.input_micro_per_mtok, 3_000_000);
    assert_eq!(s55.base.output_micro_per_mtok, 15_000_000);
    assert_eq!(s55.base.thinking_micro_per_mtok, 15_000_000);
    assert_eq!(s55.base.cache_read_micro_per_mtok, 300_000);
    assert_eq!(s55.base.cache_write_5m_micro_per_mtok, 3_750_000);
    assert_eq!(s55.base.cache_write_1h_micro_per_mtok, 6_000_000);

    let neon = mdev
        .models
        .get("gemini-4-neon")
        .ok_or("missing gemini-4-neon")?;
    assert_eq!(neon.base.input_micro_per_mtok, 1_250_000);
    assert_eq!(neon.base.output_micro_per_mtok, 10_000_000);
    assert_eq!(neon.base.cache_read_micro_per_mtok, 125_000);
    assert_eq!(neon.base.cache_write_5m_micro_per_mtok, 1_250_000);
    assert_eq!(neon.base.cache_write_1h_micro_per_mtok, 1_250_000);
    Ok(())
}

// Covers: R-PR-6 INV-4
proptest! {
    #[test]
    fn exact_decimal_parsing_roundtrips_micro_per_mtok_without_float_drift(
        in_micro in 1u64..100_000_000,
        out_micro in 1u64..200_000_000,
    ) {
        let fmt_per_mtok = |m: u64| format!("{}.{:06}", m / 1_000_000, m % 1_000_000);
        let fmt_per_tok = |m: u64| format!("0.{m:012}");

        let mdev_json = format!(
            r#"{{"openai":{{"models":{{"m":{{"cost":{{"input":{},"output":{}}}}}}}}}}}"#,
            fmt_per_mtok(in_micro),
            fmt_per_mtok(out_micro),
        );
        let mdev = parse_models_dev_catalog(&mdev_json, ts(1_765_000_000))
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        let card_m = mdev
            .models
            .get("m")
            .ok_or_else(|| TestCaseError::fail("missing model m"))?;
        prop_assert_eq!(card_m.base.input_micro_per_mtok, in_micro);
        prop_assert_eq!(card_m.base.output_micro_per_mtok, out_micro);

        let litellm_json = format!(
            r#"{{"m":{{"input_cost_per_token":{},"output_cost_per_token":{}}}}}"#,
            fmt_per_tok(in_micro),
            fmt_per_tok(out_micro),
        );
        let litellm = parse_litellm_catalog(&litellm_json, ts(1_765_000_000))
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        let card_l = litellm
            .models
            .get("m")
            .ok_or_else(|| TestCaseError::fail("missing model m"))?;
        prop_assert_eq!(card_l.base.input_micro_per_mtok, in_micro);
        prop_assert_eq!(card_l.base.output_micro_per_mtok, out_micro);
    }
}

// Covers: R-PR-7
#[test]
fn catalog_merge_prefers_litellm_and_only_uses_available_sources() {
    let rate = |v: u64| RateCard {
        base: ModelRates {
            input_micro_per_mtok: v,
            output_micro_per_mtok: v * 2,
            ..ModelRates::default()
        },
        above_200k: None,
        tier_mode: TierMode::WholeRequest,
    };

    let litellm = PriceCatalog {
        generated_at: ts(2_000),
        models: BTreeMap::from([("shared".to_owned(), rate(1_000_000))]),
    };
    let models_dev = PriceCatalog {
        generated_at: ts(2_000),
        models: BTreeMap::from([
            ("shared".to_owned(), rate(9_000_000)),
            ("gap-only".to_owned(), rate(2_000_000)),
        ]),
    };
    let merged = merge_source_catalogs(Some(&litellm), Some(&models_dev));
    assert_eq!(
        merged
            .models
            .get("shared")
            .map(|c| c.base.input_micro_per_mtok),
        Some(1_000_000)
    );
    assert_eq!(
        merged
            .models
            .get("gap-only")
            .map(|c| c.base.input_micro_per_mtok),
        Some(2_000_000)
    );

    assert_eq!(merge_source_catalogs(None, None).models.len(), 0);
    assert_eq!(merge_source_catalogs(Some(&litellm), None), litellm);
    assert_eq!(merge_source_catalogs(None, Some(&models_dev)), models_dev);
}

// Covers: R-PR-8
#[test]
fn model_lookup_normalizes_prefixes_punctuation_dates_and_effort_suffixes_without_guessing() {
    let rate = |v: u64| RateCard {
        base: ModelRates {
            input_micro_per_mtok: v,
            ..ModelRates::default()
        },
        above_200k: None,
        tier_mode: TierMode::WholeRequest,
    };
    let catalog = PriceCatalog {
        generated_at: ts(1_765_000_000),
        models: BTreeMap::from([
            ("claude-sonnet-4-6".to_owned(), rate(3_000_000)),
            ("bedrock/claude-sonnet-4-6".to_owned(), rate(3_300_000)),
            ("gemini-4-neon".to_owned(), rate(1_250_000)),
            ("gpt-5.3-codex".to_owned(), rate(1_500_000)),
        ]),
    };

    assert_eq!(
        lookup_rate_card("bedrock/claude-sonnet-4-6", &catalog)
            .map(|c| c.base.input_micro_per_mtok),
        Some(3_300_000)
    );
    assert_eq!(
        lookup_rate_card("anthropic/CLAUDE-SONNET-4.6-20260217", &catalog)
            .map(|c| c.base.input_micro_per_mtok),
        Some(3_000_000)
    );
    assert_eq!(
        lookup_rate_card("openrouter/anthropic/claude-sonnet-4-6@20260217", &catalog)
            .map(|c| c.base.input_micro_per_mtok),
        Some(3_000_000)
    );
    assert_eq!(
        lookup_rate_card("gemini-4-neon-h", &catalog).map(|c| c.base.input_micro_per_mtok),
        Some(1_250_000)
    );
    assert_eq!(
        lookup_rate_card("google/gemini-4-neon-high", &catalog)
            .map(|c| c.base.input_micro_per_mtok),
        Some(1_250_000)
    );
    assert_eq!(
        lookup_rate_card("openai/gpt-5-3-codex-latest", &catalog)
            .map(|c| c.base.input_micro_per_mtok),
        Some(1_500_000)
    );
    assert_eq!(lookup_rate_card("gpt-6.2-sol", &catalog), None);
    assert_eq!(lookup_rate_card("gpt-6.2-astra", &catalog), None);
}

// Covers: R-PR-8
proptest! {
    #[test]
    fn normalized_lookup_resolves_prefixed_dated_and_suffixed_variants(
        prefix in prop::sample::select(vec![
            "", "anthropic/", "openai/", "google/", "gemini/", "vertex_ai/", "openrouter/anthropic/"
        ]),
        suffix in prop::sample::select(vec![
            "", "-h", "-l", "-m", "-high", "-low", "-medium", "-latest"
        ]),
        with_date in any::<bool>(),
        uppercase in any::<bool>(),
    ) {
        let card = RateCard {
            base: ModelRates {
                input_micro_per_mtok: 3_000_000,
                ..ModelRates::default()
            },
            above_200k: None,
            tier_mode: TierMode::WholeRequest,
        };
        let catalog = PriceCatalog {
            generated_at: ts(1_765_000_000),
            models: BTreeMap::from([("claude-sonnet-4-6".to_owned(), card)]),
        };
        let date = if with_date { "-20260217" } else { "" };
        let mut candidate = format!("{prefix}claude-sonnet-4.6{date}{suffix}");
        if uppercase {
            candidate = candidate.to_ascii_uppercase();
        }
        prop_assert_eq!(lookup_rate_card(&candidate, &catalog), Some(&card));
    }
}

// Covers: R-PR-9
#[test]
fn rejects_malformed_wrong_root_or_empty_upstream_catalogs() {
    let now = ts(1_765_000_000);
    assert!(matches!(
        parse_litellm_catalog("{not valid json", now),
        Err(CatalogParseError::InvalidJson(_))
    ));
    assert!(matches!(
        parse_litellm_catalog("[1, 2, 3]", now),
        Err(CatalogParseError::InvalidStructure(_))
    ));
    assert!(matches!(
        parse_litellm_catalog(r#"{"sample_spec":{"max_tokens":100}}"#, now),
        Err(CatalogParseError::EmptyCatalog)
    ));

    assert!(matches!(
        parse_models_dev_catalog("{not valid json", now),
        Err(CatalogParseError::InvalidJson(_))
    ));
    assert!(matches!(
        parse_models_dev_catalog(r#""hello""#, now),
        Err(CatalogParseError::InvalidStructure(_))
    ));
    assert!(matches!(
        parse_models_dev_catalog(r#"{"anthropic":{"models":{}}}"#, now),
        Err(CatalogParseError::EmptyCatalog)
    ));
}

// Covers: R-PR-10
#[test]
fn auto_review_uses_event_date_only_when_the_recorded_model_lacks_rates()
-> Result<(), Box<dyn std::error::Error>> {
    let mut catalog = PriceCatalog::default();
    let mut ev = make_event(
        Tool::Codex,
        "codex-auto-review",
        "review",
        TokenCounts {
            input_tokens: 1000,
            ..Default::default()
        },
    );
    let mut events = vec![];
    for (when, model, rate) in [
        ("2025-09-14T23:59:59Z", "gpt-5", 1),
        ("2025-09-15T00:00:00Z", "gpt-5-codex", 2),
        ("2025-11-13T00:00:00Z", "gpt-5.1-codex", 3),
        ("2025-12-11T00:00:00Z", "gpt-5.2-codex", 4),
        ("2026-02-05T00:00:00Z", "gpt-5.3-codex", 5),
        ("2026-03-05T00:00:00Z", "gpt-5.4", 6),
        ("2026-07-30T01:59:59+02:00", "gpt-5.4", 6),
        ("2026-07-30T00:00:00Z", "gpt-5.6-luna", 7),
    ] {
        ev.timestamp = when.parse()?;
        catalog.models.insert(
            model.into(),
            RateCard {
                base: ModelRates {
                    input_micro_per_mtok: rate,
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        events.push(ev.clone());
    }
    let report = price_events(&events, &catalog);
    assert_eq!(
        report.cost_by_model,
        BTreeMap::from([("codex-auto-review".into(), 34)])
    );
    assert_eq!(report.unpriced_events, 0);
    let luna = catalog
        .models
        .remove("gpt-5.6-luna")
        .ok_or("missing fixture")?;
    assert_eq!(price_events(&events, &catalog).unpriced_events, 1);
    catalog.models.insert("gpt-5.6-luna".into(), luna);
    ev.tool = Tool::ClaudeCode;
    assert_eq!(price_events(&[ev], &catalog).unpriced_events, 1);
    catalog.models.insert("codex-auto-review".into(), luna);
    assert_eq!(price_events(&events, &catalog).total_cost_nanodollars, 56);
    Ok(())
}

// Covers: R-PR-6 R-PR-12 R-PR-13
#[test]
fn unknown_cache_components_never_acquire_an_input_multiplier()
-> Result<(), Box<dyn std::error::Error>> {
    let catalog = parse_litellm_catalog(
        r#"{
        "claude-test":{"input_cost_per_token":3e-6,"output_cost_per_token":15e-6,
                       "cache_creation_input_token_cost":4e-6}
    }"#,
        ts(0),
    )?;
    // Input and five-minute writes are priced. Neither a read nor an hour write is.
    for (read, hour) in [(0, 0), (10_000, 0), (0, 10_000), (10_000, 10_000)] {
        let event = make_event(
            Tool::ClaudeCode,
            "claude-test",
            "response",
            TokenCounts {
                input_tokens: 1000,
                cache_write_5m_tokens: 500,
                cache_read_tokens: read,
                cache_write_1h_tokens: hour,
                ..Default::default()
            },
        );
        assert_eq!(
            price_events([&event], &catalog).total_cost_nanodollars,
            5_000_000
        );
    }
    Ok(())
}

// Covers: R-PR-6 R-PR-7 R-PR-13
#[test]
fn secondary_rates_fill_only_matching_provider_tier_and_duration()
-> Result<(), Box<dyn std::error::Error>> {
    let primary = parse_litellm_catalog(
        r#"{"claude-test":{
        "litellm_provider":"anthropic","input_cost_per_token":4e-6,"output_cost_per_token":2e-5,
        "cache_creation_input_token_cost":0,"input_cost_per_token_above_200k_tokens":8e-6
    }}"#,
        ts(0),
    )?;
    let secondary = parse_models_dev_catalog(
        r#"{
        "a-reseller":{"models":{"claude-test":{"cost":{"input":1,"output":2,"cache_read":1,"cache_write_1h":10}}}},
        "anthropic":{"models":{"claude-test":{"cost":{"input":5,"output":25,"cache_read":0.2,"cache_write":7,
            "context_over_200k":{"input":9,"cache_read":0.6}}}}}
    }"#,
        ts(0),
    )?;
    let catalog = merge_source_catalogs(Some(&primary), Some(&secondary));
    for (input, expected) in [(100, 600_000), (200_001, 1_600_608_000)] {
        let mut event = make_event(
            Tool::ClaudeCode,
            "claude-test",
            "one",
            TokenCounts {
                input_tokens: input,
                cache_read_tokens: 1000,
                cache_write_5m_tokens: 100,
                cache_write_1h_tokens: 100,
                ..Default::default()
            },
        );
        event.provider = Some("anthropic".into());
        assert_eq!(
            price_events([&event], &catalog).total_cost_nanodollars,
            expected
        );
    }
    Ok(())
}

// Covers: R-PR-7 R-PR-8
#[test]
fn publisher_and_recorded_provider_beat_first_reseller_and_ambiguous_matches()
-> Result<(), Box<dyn std::error::Error>> {
    let primary = parse_litellm_catalog(
        r#"{"gemini/gemini-4-neon":{
        "litellm_provider":"gemini","input_cost_per_token":3e-6,"output_cost_per_token":15e-6,
        "cache_read_input_token_cost":1.5e-7
    }}"#,
        ts(0),
    )?;
    let secondary = parse_models_dev_catalog(
        r#"{
        "a-reseller":{"models":{"gemini-4-neon":{"cost":{"input":1.5,"output":7.5,"cache_read":0.075}},
                                 "mystery":{"cost":{"input":1,"output":2}}}},
        "google":{"models":{"gemini-4-neon":{"cost":{"input":4,"output":20,"cache_read":0.25}}}},
        "other":{"models":{"mystery":{"cost":{"input":10,"output":20}}}}
    }"#,
        ts(0),
    )?;
    let catalog = merge_source_catalogs(Some(&primary), Some(&secondary));
    let mut event = make_event(
        Tool::Antigravity,
        "gemini-4-neon-h",
        "one",
        TokenCounts {
            input_tokens: 1000,
            cache_read_tokens: 1000,
            ..Default::default()
        },
    );
    for (provider, expected) in [
        (None, 3_150_000),
        (Some("google"), 3_150_000),
        (Some("a-reseller"), 1_575_000),
    ] {
        event.provider = provider.map(str::to_owned);
        assert_eq!(
            price_events([&event], &catalog).total_cost_nanodollars,
            expected
        );
    }
    event.provider = None;
    event.model = "mystery".into();
    let report = price_events([&event], &catalog);
    assert_eq!(report.unpriced_events, 1);
    assert_eq!(report.total_cost_nanodollars, 0);
    Ok(())
}

// Covers: R-PR-3 R-PR-7 R-PR-8
#[test]
fn conflicting_gateway_and_release_prices_stop_fallback() -> Result<(), Box<dyn std::error::Error>> {
    let catalog = parse_models_dev_catalog(
        r#"{
            "neon_desktop":{"models":{
                "gpt-5-20260101":{"cost":{"input":1,"output":2}},
                "gpt-5-20260201":{"cost":{"input":3,"output":4}}
            }},
            "openai":{"models":{"gpt-5":{"cost":{"input":5,"output":6}}}},
            "deepseek":{"models":{
                "deepseek-v4.1-flash-1017":{"cost":{"input":1,"output":2}},
                "deepseek-v4@1-flash-1017":{"cost":{"input":3,"output":4}},
                "deepseek-flash":{"cost":{"input":5,"output":6}}
            }}
        }"#,
        ts(0),
    )?;
    for (model, provider) in [
        ("gpt-5", "neon_desktop"),
        ("DEEPSEEK-V4.1-FLASH-1017", "deepseek"),
    ] {
        let mut event = make_event(
            Tool::Antigravity,
            model,
            "one",
            TokenCounts {
                input_tokens: 1000,
                ..Default::default()
            },
        );
        event.provider = Some(provider.to_owned());
        let report = price_events([&event], &catalog);
        assert_eq!(report.unpriced_events, 1, "{model}");
        assert_eq!(report.total_cost_nanodollars, 0);
    }
    Ok(())
}
