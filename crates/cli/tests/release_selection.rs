use proptest::prelude::*;
use tokonomi_cli::release::{Release, listing, reserve_candidate, select};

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

    // Covers: R-REL-17, R-REL-18, INV-7
    #[test]
    fn reservations_survive_failure_and_cannot_be_reassigned(n in 1u32..5000) {
        let old = "a".repeat(40);
        let new = "b".repeat(40);
        let label = format!("1.0.0-rc.{n}");
        let mut reserved = vec![Release {published:false,commit:old.clone(),..published(&label)}];
        prop_assert!(reserve_candidate("1.0.0",&new,&[],&mut reserved,Some(&label)).is_err());
        prop_assert_eq!(reserve_candidate("1.0.0",&old,&[],&mut reserved,Some(&label)),Ok(label.clone()));
        for offset in 1..=2 {
            prop_assert_eq!(reserve_candidate("1.0.0",&new,&[],&mut reserved,None),Ok(format!("1.0.0-rc.{}",n+offset)));
        }
        prop_assert!(reserve_candidate("1.0.0",&old,&[published(&label)],&mut reserved,Some(&label)).is_err());
    }
}

// Covers: R-REL-16, R-REL-17, R-REL-1
#[test]
fn published_stable_closes_the_target() -> Result<(), String> {
    let history = ["1.9.0", "1.10.0", "2.1.0-rc.12"].map(published);
    let mut reserved = vec![];
    let commit = "a".repeat(40);
    for invalid in ["1.9.1", "1.10.0", "1.11.0-rc.1", "v1.11.0", "1.011.0"] {
        assert!(reserve_candidate(invalid, &commit, &history, &mut reserved, None).is_err());
    }
    assert!(reserved.is_empty());
    assert_eq!(
        reserve_candidate("1.11.0", &commit, &history, &mut reserved, None)?,
        "1.11.0-rc.1"
    );
    assert_eq!(
        reserve_candidate("2.1.0", &commit, &history, &mut reserved, None)?,
        "2.1.0-rc.13"
    );
    Ok(())
}

// Covers: R-REL-25, R-REL-5
#[test]
fn history_identifies_both_channels_in_numeric_order() -> Result<(), String> {
    let mut history = ["1.0.0", "2.0.0-rc.2", "1.0.0-rc.9", "2.0.0-rc.10"]
        .map(published)
        .to_vec();
    history.push(Release {
        published: false,
        ..published("3.0.0")
    });
    let output = listing(&history);
    assert!(!output.contains("3.0.0"));
    let mut lines = output.lines();
    for (index, active) in [(3, Some("rc")), (1, None), (0, Some("stable")), (2, None)] {
        let item = &history[index];
        let line = lines
            .find(|l| l.contains(&item.url))
            .ok_or_else(|| output.clone())?;
        assert!(line.contains(&item.label) && line.contains(&item.commit[..7]));
        if let Some(channel) = active {
            assert!(line.contains(channel));
            assert!(line.contains('*') || line.contains("current") || line.contains("active"));
        }
    }
    Ok(())
}
