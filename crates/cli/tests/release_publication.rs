#[path = "release/support.rs"]
mod support;

use support::{COMMIT, TestSigner, candidate};
use tokonomi_cli::release::publication::{candidate_formula, formula, promote_packages};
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
    assert!(generated.contains(r#"conflicts_with "aryank1511/tap/tokonomi-rc""#));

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

// Covers: R-REL-26, R-REL-35, R-REL-56, R-REL-57, R-REL-58
#[test]
fn candidate_formula_is_signed_channel_specific_and_monotonic() -> Result<(), String> {
    let rc = published(RC);
    let mut artifacts = candidate(RC)?;
    let body = candidate_formula(&rc, &artifacts, None, &SIGNER)?.ok_or("missing RC formula")?;
    assert!(body.starts_with("class TokonomiRc < Formula"));
    assert!(body.contains(r#"conflicts_with "aryank1511/tap/tokonomi""#));
    assert!(body.contains(r#"bin.install "tokonomi""#));
    assert!(body.contains(r#"libexec.install "release.json""#));
    assert_eq!(body.matches("url \"").count(), 4);
    for pkg in &artifacts.packages {
        if !pkg.platform.starts_with("windows") {
            assert!(body.contains(&format!("/download/v{RC}/tokonomi-{}.tar.gz", pkg.platform)));
            assert!(body.contains(&sha256_hex(&pkg.archive)));
        }
    }
    let render = |old: &str| candidate_formula(&rc, &artifacts, Some(old), &SIGNER);
    assert_eq!(render(&body)?, None);
    assert_eq!(render(&body.replace(RC, "1.2.0-rc.1"))?, Some(body.clone()));
    for bad in [
        body.replace(RC, "1.2.0-rc.10"),
        body.replace(RC, "1.1.0"),
        format!("{body}# edited"),
    ] {
        assert!(render(&bad).is_err());
    }
    let stable = published("1.2.0");
    let packages = promote_packages(&rc, true, std::slice::from_ref(&rc), &artifacts, &SIGNER)?;
    assert!(candidate_formula(&stable, &packages, None, &SIGNER).is_err());
    assert!(formula(&stable, &packages, Some(&body), &SIGNER).is_err());
    let mut draft = rc.clone();
    draft.published = false;
    assert!(candidate_formula(&draft, &artifacts, None, &SIGNER).is_err());
    assert!(candidate_formula(&published("1.2.0-rc.3"), &artifacts, None, &SIGNER).is_err());
    artifacts.signature.clear();
    assert!(candidate_formula(&rc, &artifacts, Some(&body), &SIGNER).is_err());
    Ok(())
}
