use proptest::prelude::*;
use serde_json::json;
use tokonomi_core::billing::monthly_share;
use tokonomi_integrations::config::parse_tokonomi_config;

proptest! {
    // Covers: R-BILL-2 R-BILL-4 INV-4
    #[test]
    fn annual_allocation_matches_calendar_remainder_distribution(price in any::<u64>()) {
        let mut total = 0u128;
        for i in 0..12 {
            let expected = price / 12 + u64::from(u64::from(i) < price % 12);
            prop_assert_eq!(monthly_share(price, 12, i), Some(expected));
            total += u128::from(expected);
        }
        prop_assert_eq!(total, u128::from(price));
        prop_assert_eq!(monthly_share(price, 12, 12), None);
        prop_assert_eq!(monthly_share(price, 1, 0), Some(price));
    }
}

// Covers: R-MAN-4 R-LFT-6
#[test]
fn rejects_invalid_aliases_and_rates() {
    for invalid in [
        json!({"model_aliases":{"a":"b","b":"c"}}),
        json!({"model_aliases":{"":"test"}}),
        json!({"pricing_overrides":{"m":{"base":{"input_micro_per_mtok":-1}}}}),
    ] {
        assert!(
            parse_tokonomi_config(&invalid.to_string()).is_err(),
            "{invalid}"
        );
    }
}

// Covers: R-PAY-1 R-LFT-6
#[test]
fn subscriptions_require_unique_ids_and_reject_obsolete_billing_fields() {
    let plan = json!({"id":"one","provider":"openai","plan":"plus"});
    for invalid in [
        json!({"billing":{}}),
        json!({"subscriptions":[plan,plan]}),
        json!({"subscriptions":[{"provider":"openai","plan":"plus"}]}),
    ] {
        assert!(
            parse_tokonomi_config(&invalid.to_string()).is_err(),
            "{invalid}"
        );
    }
    for (key, value) in [
        ("id", json!("bad id")),
        ("provider", json!(" ")),
        ("plan", json!("")),
        ("period", json!("quarterly")),
        ("include_in_roi", json!("false")),
        ("payer", json!("personal")),
        ("custom_monthly_usd", json!(20)),
    ] {
        let mut invalid = plan.clone();
        invalid[key] = value;
        assert!(
            parse_tokonomi_config(&json!({"subscriptions":[invalid]}).to_string()).is_err(),
            "{invalid}"
        );
    }
}

// Covers: R-PAY-4
#[test]
fn mappings_require_selectors_and_one_existing_target() {
    let parse = |rule| {
        parse_tokonomi_config(
            &json!({
                "subscriptions":[{"id":"one","provider":"openai","plan":"plus"}],
                "usage_mappings":[rule]
            })
            .to_string(),
        )
    };
    for rule in [
        json!({"api":true}),
        json!({"tool":"codex"}),
        json!({"provider":" ","api":true}),
        json!({"tool":"codex","api":false}),
        json!({"tool":"codex","subscription_id":"missing"}),
        json!({"tool":"codex","subscription_id":"one","api":true}),
    ] {
        assert!(parse(rule.clone()).is_err(), "{rule}");
    }
    assert!(parse(json!({"tool":"codex","provider":"openai","subscription_id":"one"})).is_ok());
    assert!(parse(json!({"machine_id":"m_test","api":true})).is_ok());
}

// Covers: INV-4
#[test]
fn billing_and_pricing_code_exclude_floating_point_operations() -> std::io::Result<()> {
    fn lint(path: &std::path::Path) -> std::io::Result<()> {
        if path.is_dir() {
            for entry in std::fs::read_dir(path)? {
                lint(&entry?.path())?;
            }
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let s = std::fs::read_to_string(path)?;
            for word in ["f32", "f64", "as_f64"] {
                assert!(
                    !s.split("#[cfg(test)]").next().unwrap_or("").contains(word),
                    "{} uses {word}",
                    path.display()
                );
            }
        }
        Ok(())
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    for path in [
        "src/billing.rs",
        "src/billing",
        "src/pricing",
        "../hub/src/api/billing.rs",
    ] {
        let file = root.join(path);
        if file.exists() {
            lint(&file)?;
        }
    }
    Ok(())
}
