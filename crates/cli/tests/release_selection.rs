use proptest::prelude::*;
use tokonomi_cli::release::{Release, select};

fn published(label: &str) -> Release {
    Release {
        label: label.into(),
        commit: "c".repeat(40),
        url: format!("https://example.invalid/releases/tag/v{label}"),
        published: true,
    }
}

// Covers: R-REL-1, R-REL-2, R-REL-3, R-REL-4, R-REL-5
#[test]
fn rc_is_explicit_and_superseded_labels_remain_addressable() -> Result<(), String> {
    let mut history = vec![published("0.1.0-rc.1")];
    for selector in [None, Some("stable")] {
        assert!(select(&history, selector).is_err_and(|e| e.contains("rc")));
    }
    assert_eq!(select(&history, Some("rc"))?, "0.1.0-rc.1");
    history.extend(["0.1.0", "0.1.0-rc.2", "other-tag"].map(published));
    history.push(Release {
        published: false,
        ..published("9.0.0-rc.1")
    });
    history.push(Release {
        published: false,
        ..published("9.0.0")
    });
    assert!(select(&history, Some("rc")).is_err());
    assert_eq!(select(&history, Some("0.1.0-rc.1"))?, "0.1.0-rc.1");
    for selector in [
        "0.1.0-rc.3",
        "9.0.0",
        "9.0.0-rc.1",
        "other-tag",
        "nightly",
        "latest",
        "v0.1.0",
        "0.1.0-rc.0",
        "0.1.0-rc.01",
        "0.01.0",
        "0.1",
        "0.1.0+build",
        "0.1.0 ",
        "",
    ] {
        assert!(select(&history, Some(selector)).is_err(), "{selector}");
    }
    assert_eq!(select(&history, None)?, "0.1.0");
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig {failure_persistence: None, ..ProptestConfig::default()})]
    // Covers: R-REL-1, R-REL-2, R-REL-3, R-REL-5
    #[test]
    fn numeric_selection_matches_maximum_tuple(
        versions in prop::collection::vec((0u16..25, 0u16..25, 0u16..25, 0u16..100), 1..32)
    ) {
        let stable = versions.iter().filter(|v| v.3==0).map(|v| (v.0,v.1,v.2)).max();
        let rc = versions.iter().filter(|v| v.3>0 && Some((v.0,v.1,v.2)) > stable).max();
        let history:Vec<_> = versions.iter().map(|(a,b,c,n)| {
            let mut label = format!("{a}.{b}.{c}");
            if *n>0 {label.push_str(&format!("-rc.{n}"));}
            published(&label)
        }).collect();
        prop_assert_eq!(select(&history,Some("rc")).ok(),rc.map(|(a,b,c,n)|format!("{a}.{b}.{c}-rc.{n}")));
        for selector in [None,Some("stable")] {
            prop_assert_eq!(select(&history,selector).ok(),stable.map(|(a,b,c)|format!("{a}.{b}.{c}")));
        }
    }
}
