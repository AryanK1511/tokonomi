use proptest::prelude::*;
use serde_json::json;
use tokonomi_core::billing::monthly_share;
use tokonomi_integrations::config::parse_tokonomi_config;

proptest! {
 // Covers: R-BILL-2 R-BILL-4 INV-4
 #[test]
 fn allocation_matches_remaining_balance_division_exactly(price in any::<u64>(),months in 1_u32..=120){
  let mut total=0u128;
  let mut remaining=price;
  for i in 0..months{
   let expected=remaining.div_ceil(u64::from(months-i));
   prop_assert_eq!(monthly_share(price,months,i),Some(expected));
   remaining-=expected;
   total+=u128::from(expected);
  }
  prop_assert_eq!(total,u128::from(price));
  prop_assert_eq!(monthly_share(price,months,months),None);
 }
}

// Covers: R-PAY-1 R-MAN-4 R-LFT-6 R-BILL-1
#[test]
fn invalid_cost_inputs_are_rejected_without_floating_point_fallback() {
    let account = json!({"id":"a","name":"A","payer":"personal","kind":"subscription"});
    let charge = json!({"id":"one","month":"2026-01","kind":"payment","nanodollars":"5"});
    for invalid in [
        json!({"billing":{"accounts":[account,account]}}),
        json!({"billing":{"accounts":[{"id":"a","name":"A","payer":"x","kind":"unknown"}]}}),
        json!({"billing":{"assignments":[{"account":"missing","tool":"codex"}]}}),
        json!({"model_aliases":{"a":"b","b":"c"}}),
        json!({"model_aliases":{"":"test"}}),
        json!({"pricing_overrides":{"m":{"base":{"input_micro_per_mtok":-1}}}}),
        json!({"billing":{"accounts":[{"id":"a","name":"A","payer":"personal","kind":"metered","charges":[charge,charge]}]}}),
    ] {
        assert!(
            parse_tokonomi_config(&invalid.to_string()).is_err(),
            "{invalid}"
        );
    }
    for price in [
        json!({"month":"2026-01","months":0,"nanodollars":"1"}),
        json!({"month":"2026-13","months":1,"nanodollars":"1"}),
        json!({"month":"2026-12","months":1,"nanodollars":"-1"}),
        json!({"month":"2026-12","months":1,"nanodollars":"1e3"}),
        json!({"month":"2026-12","months":1,"nanodollars":"18446744073709551616"}),
    ] {
        let mut invalid = account.clone();
        invalid["prices"] = json!([price]);
        assert!(
            parse_tokonomi_config(&json!({"billing":{"accounts":[invalid]}}).to_string()).is_err()
        );
    }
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
        "../integrations/src/providers",
        "../hub/src/api/billing.rs",
    ] {
        let file = root.join(path);
        if file.exists() {
            lint(&file)?;
        }
    }
    Ok(())
}
