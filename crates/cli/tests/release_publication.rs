#[path = "release/support.rs"]
mod support;

use support::{COMMIT, TestSigner, candidate};
use tokonomi_cli::release::publication::{formula, promote_packages};
use tokonomi_cli::release::{Release, verify_package};
use tokonomi_core::model::sha256_hex;

const SIGNER: TestSigner = TestSigner("trusted");
const RC: &str = "1.2.0-rc.2";

fn published(label: &str) -> Release {
    Release {
        label: label.into(),
        commit: COMMIT.into(),
        url: format!("https://github.com/AryanK1511/tokonomi/releases/tag/v{label}"),
        published: true,
    }
}

// Covers: INV-8, R-REL-26, R-REL-35
#[test]
fn promotion_reuses_exact_candidate_executables_and_generates_verified_formula()
-> Result<(), String> {
    let rc_artifacts = candidate(RC)?;
    let mut newer = published("1.2.0-rc.3");
    newer.commit = "b".repeat(40);
    let history = [published(RC), newer];

    let stable = promote_packages(&history[0], true, &history, &rc_artifacts, &SIGNER)?;
    let stable_release = published("1.2.0");
    let generated =
        formula(&stable_release, &stable, None, &SIGNER)?.ok_or("expected new formula")?;
    assert!(!generated.contains("-rc."));
    assert!(generated.contains("release.json"));

    for old in &rc_artifacts.packages {
        verify_package(&stable, "1.2.0", &old.platform, &SIGNER)?;
        let new = stable
            .packages
            .iter()
            .find(|p| p.platform == old.platform)
            .ok_or("missing build")?;
        assert_eq!(old.executable, new.executable);
        assert_ne!(old.metadata, new.metadata);
        if !old.platform.starts_with("windows") {
            assert!(generated.contains(&format!("tokonomi-{}.tar.gz", old.platform)));
            assert!(generated.contains(&sha256_hex(&new.archive)));
        }
    }

    // Identical existing formula is a no-op; rollback, RC, unpublished, or tampered are rejected.
    assert_eq!(
        formula(&stable_release, &stable, Some(&generated), &SIGNER)?,
        None
    );
    let newer_formula = generated.replace("1.2.0", "2.0.0");
    assert!(formula(&stable_release, &stable, Some(&newer_formula), &SIGNER).is_err());
    assert!(formula(&history[0], &rc_artifacts, None, &SIGNER).is_err());
    assert!(
        formula(
            &Release {
                published: false,
                ..stable_release.clone()
            },
            &stable,
            None,
            &SIGNER
        )
        .is_err()
    );
    let mut tampered = stable;
    tampered.signature.clear();
    assert!(formula(&stable_release, &tampered, None, &SIGNER).is_err());
    Ok(())
}
