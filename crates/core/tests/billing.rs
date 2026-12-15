use serde_json::json;
use tokonomi_integrations::config::parse_tokonomi_config;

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

// Covers: R-CFG-43 R-LFT-6 R-CFG-9
#[test]
fn retired_config_keys_have_no_effect_and_other_unknown_keys_still_fail()
-> Result<(), Box<dyn std::error::Error>> {
    let plain = json!({"reporting_time_zone":"America/Toronto"});
    let mut legacy = plain.clone();
    legacy["subscriptions"] = json!([{"id":"old","provider":"unknown","plan":"retired"}]);
    legacy["usage_mappings"] = json!([{"tool":"codex","subscription_id":"missing"}]);
    assert_eq!(
        parse_tokonomi_config(&legacy.to_string())?,
        parse_tokonomi_config(&plain.to_string())?
    );
    legacy["unexpected"] = json!(true);
    assert!(parse_tokonomi_config(&legacy.to_string()).is_err());
    Ok(())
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
