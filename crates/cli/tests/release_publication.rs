#[path = "release/support.rs"]
mod support;
use support::{COMMIT, PLATFORMS, TestSigner, candidate};
use tokonomi_cli::release::publication::{
    Checkout, Step, build_local, check, promote, publish_candidate, update_tap,
};
use tokonomi_cli::release::{Release, verify_package};
use tokonomi_core::model::sha256_hex;

const RC: &str = "1.2.0-rc.2";
const SIGNER: TestSigner = TestSigner("trusted");

fn published(label: &str) -> Release {
    Release {
        label: label.into(),
        commit: COMMIT.into(),
        url: format!("https://github.com/AryanK1511/tokonomi/releases/tag/v{label}"),
        published: true,
    }
}

fn clean() -> Checkout<'static> {
    Checkout {
        version: "1.2.0",
        head: COMMIT,
        origin_main: COMMIT,
        dirty: false,
    }
}

// Covers: R-REL-6, R-REL-12
#[test]
fn local_build_returns_the_archive_on_an_unpublished_topic_branch()
-> Result<(), Box<dyn std::error::Error>> {
    let topic = Checkout {
        origin_main: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        dirty: true,
        ..clean()
    };
    let dir = tempfile::TempDir::new()?;
    let mut state = 0;
    let output = build_local(&topic, dir.path(), &mut |step| {
        match (state, step) {
            (0, Step::BuildDashboard) | (1, Step::BuildExecutable) => {}
            (2, Step::Archive(path)) => {
                assert!(path.starts_with(dir.path()));
                std::fs::write(path, b"local archive").map_err(|e| e.to_string())?;
            }
            (_, other) => return Err(format!("unexpected local operation {other:?}")),
        }
        state += 1;
        Ok(())
    })?;
    assert_eq!(state, 3);
    assert_eq!(std::fs::read(output)?, b"local archive");
    Ok(())
}

// Covers: R-REL-6, R-REL-13, R-REL-14, R-REL-15
#[test]
fn local_checks_on_a_topic_branch_cover_installed_assets_and_cleanup() -> Result<(), String> {
    use Step::*;
    let topic = Checkout {
        origin_main: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        dirty: true,
        ..clean()
    };
    let mut required = vec![
        Rust,
        WebTests,
        Typecheck,
        Version,
        Help,
        LocalNoScan,
        CheckCleanup,
    ];
    let mut sequence = [
        BuildDashboard,
        BuildExecutable,
        Install,
        StartHubNoScan,
        Dashboard,
        Assets,
        StopHub,
        Uninstall,
    ]
    .into_iter()
    .peekable();
    check(&topic, &[], &mut |step| {
        assert!(!matches!(step, Publish { .. } | Upload(_) | PushFormula(_)));
        required.retain(|expected| *expected != step);
        if sequence.peek() == Some(&step) {
            sequence.next();
        }
        Ok(())
    })?;
    assert!(required.is_empty(), "missing {required:?}");
    assert_eq!(sequence.next(), None, "incomplete package smoke test");
    assert!(check(&topic, &[published("1.2.0")], &mut |_| Ok(())).is_err());
    for failure in [
        Rust,
        WebTests,
        Typecheck,
        BuildExecutable,
        Dashboard,
        Assets,
        CheckCleanup,
    ] {
        let mut stopped = false;
        let result = check(&topic, &[], &mut |step| {
            if step == StopHub {
                stopped = true;
            }
            if step == failure {
                return Err(format!("failed {failure:?}"));
            }
            Ok(())
        });
        assert!(result.is_err_and(|e| e.contains(&format!("{failure:?}"))));
        if matches!(failure, Dashboard | Assets) {
            assert!(stopped);
        }
    }
    Ok(())
}

// Covers: R-REL-16, R-REL-19, R-REL-20, R-REL-21, INV-7
#[test]
fn candidate_publication_requires_clean_pinned_source_and_all_uploads() -> Result<(), String> {
    let release = candidate(RC)?;
    for source in [
        Checkout {
            dirty: true,
            ..clean()
        },
        Checkout {
            head: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            ..clean()
        },
        Checkout {
            version: "1.2.1",
            ..clean()
        },
    ] {
        let mut calls = 0;
        assert!(
            publish_candidate(&source, &[], &release, &SIGNER, &mut |_| {
                calls += 1;
                Ok(())
            })
            .is_err()
        );
        assert_eq!(calls, 0);
    }
    for blocked in [RC, "1.2.0", "1.3.0"] {
        assert!(
            publish_candidate(
                &clean(),
                &[published(blocked)],
                &release,
                &SIGNER,
                &mut |_| Ok(())
            )
            .is_err()
        );
    }
    for missing in 0..5 {
        let mut partial = candidate(RC)?;
        partial.packages.remove(missing);
        assert!(publish_candidate(&clean(), &[], &partial, &SIGNER, &mut |_| Ok(())).is_err());
    }
    for fail in [true, false] {
        let mut uploads = vec![];
        let mut published_tags = vec![];
        let result = publish_candidate(&clean(), &[], &release, &SIGNER, &mut |step| {
            match step {
                Step::Upload(name) => {
                    if fail && name.ends_with(".zip") {
                        return Err("upload refused".into());
                    }
                    uploads.push(name.to_owned());
                }
                Step::Publish {
                    label,
                    commit,
                    prerelease,
                } => {
                    assert!(prerelease);
                    assert_eq!(commit, COMMIT);
                    for p in PLATFORMS {
                        assert!(
                            uploads
                                .iter()
                                .any(|n| n.starts_with(&format!("tokonomi-{p}.")))
                        );
                    }
                    assert!(uploads.iter().any(|n| n == "SHA256SUMS"));
                    published_tags.push(label.to_owned());
                }
                Step::TestFormula(_) | Step::PushFormula(_) => return Err("RC touched Tap".into()),
                _ => {}
            }
            Ok(())
        });
        if fail {
            assert!(result.is_err_and(|e| e.contains(RC) && e.contains("upload")));
            assert!(published_tags.is_empty());
        } else {
            result?;
            assert_eq!(published_tags, [RC]);
        }
    }
    Ok(())
}

// Covers: R-REL-22, R-REL-23, R-REL-26, INV-7, INV-8
#[test]
fn stable_promotes_the_selected_older_candidate_without_rebuilding() -> Result<(), String> {
    let release = candidate(RC)?;
    let mut newer = published("1.2.0-rc.3");
    newer.commit = "b".repeat(40);
    let history = [published(RC), newer];
    let mut published_stable = false;
    let mut tested = String::new();
    let mut pushed = false;
    let stable = promote(
        &history[0],
        true,
        &history,
        &release,
        &SIGNER,
        &mut |step| {
            match step {
                Step::BuildDashboard | Step::BuildExecutable => return Err("rebuild".into()),
                Step::Publish {
                    label,
                    commit,
                    prerelease,
                } => {
                    assert_eq!((label, commit, prerelease), ("1.2.0", COMMIT, false));
                    assert!(!published_stable);
                    published_stable = true;
                }
                Step::TestFormula(formula) => {
                    assert!(published_stable);
                    tested = formula.into();
                }
                Step::PushFormula(formula) => {
                    assert!(!tested.is_empty());
                    assert_eq!(formula, tested);
                    pushed = true;
                }
                _ => {}
            }
            Ok(())
        },
    )?;
    assert!(published_stable && pushed);
    assert!(!tested.contains("-rc."));
    for old in &release.packages {
        verify_package(&stable, "1.2.0", &old.platform, &SIGNER)?;
        let new = stable
            .packages
            .iter()
            .find(|p| p.platform == old.platform)
            .ok_or("missing build")?;
        assert_eq!(old.executable, new.executable);
        assert_ne!(old.metadata, new.metadata);
        if !old.platform.starts_with("windows") {
            assert!(tested.contains(&format!("tokonomi-{}.tar.gz", old.platform)));
            assert!(tested.contains(&sha256_hex(&new.archive)));
        }
    }
    assert!(tested.contains("release.json"));
    Ok(())
}

// Covers: R-REL-9, R-REL-20, R-REL-22, R-REL-23, INV-7
#[test]
fn invalid_promotions_cannot_mutate_any_published_release() -> Result<(), String> {
    for issue in [
        "not published",
        "checks",
        "missing",
        "digest",
        "signature",
        "wrong commit",
        "already stable",
        "older",
    ] {
        let mut rc = published(RC);
        let mut artifacts = candidate(RC)?;
        let mut history = vec![];
        match issue {
            "not published" => rc.published = false,
            "missing" => artifacts.packages.clear(),
            "digest" => artifacts.packages[0].executable.push(1),
            "signature" => artifacts.signature.clear(),
            "wrong commit" => rc.commit = "d".repeat(40),
            "already stable" => history.push(published("1.2.0")),
            "older" => history.push(published("1.3.0")),
            _ => {}
        }
        history.push(rc.clone());
        let mut changed = false;
        let result = promote(
            &rc,
            issue != "checks",
            &history,
            &artifacts,
            &SIGNER,
            &mut |step| {
                changed |= matches!(step, Step::Publish { .. } | Step::PushFormula(_));
                Ok(())
            },
        );
        assert!(result.is_err() && !changed, "{issue}");
    }
    Ok(())
}

// Covers: R-REL-27, R-REL-28, R-REL-35, INV-7
#[test]
fn failed_tap_push_retries_only_the_verified_formula() -> Result<(), String> {
    let rc = published(RC);
    let artifacts = candidate(RC)?;
    let mut stable_count = 0;
    let failed = promote(
        &rc,
        true,
        std::slice::from_ref(&rc),
        &artifacts,
        &SIGNER,
        &mut |step| {
            match step {
                Step::Publish { .. } => stable_count += 1,
                Step::PushFormula(_) => return Err("Tap push denied".into()),
                _ => {}
            }
            Ok(())
        },
    );
    assert_eq!(stable_count, 1);
    assert!(failed.is_err_and(|e| e.contains("just release-homebrew 1.2.0")));
    let stable = published("1.2.0");
    let mut packages = candidate("1.2.0")?;
    let mut formula = String::new();
    update_tap(&stable, &packages, None, &SIGNER, &mut |step| match step {
        Step::TestFormula(_) => Ok(()),
        Step::PushFormula(body) => {
            formula = body.into();
            Ok(())
        }
        _ => Err("retried more than the Tap".into()),
    })?;
    assert!(!formula.is_empty());
    update_tap(&stable, &packages, Some(&formula), &SIGNER, &mut |step| {
        assert!(matches!(step, Step::TestFormula(_)));
        Ok(())
    })?;
    let newer = formula.replace("1.2.0", "2.0.0");
    assert!(update_tap(&stable, &packages, Some(&newer), &SIGNER, &mut |_| Ok(())).is_err());
    assert!(update_tap(&rc, &artifacts, None, &SIGNER, &mut |_| Ok(())).is_err());
    assert!(
        update_tap(
            &Release {
                published: false,
                ..stable.clone()
            },
            &packages,
            None,
            &SIGNER,
            &mut |_| Ok(())
        )
        .is_err()
    );
    packages.signature.clear();
    assert!(update_tap(&stable, &packages, None, &SIGNER, &mut |_| Ok(())).is_err());
    Ok(())
}
