//! Release commands with external build, GitHub and Homebrew operations supplied by the caller.

use super::{Release, Signature, SignedRelease};

#[derive(Debug)]
pub struct Checkout<'a> {
    pub version: &'a str,
    pub head: &'a str,
    pub origin_main: &'a str,
    pub dirty: bool,
}

#[derive(Debug, PartialEq)]
pub enum Step<'a> {
    Rust,
    WebTests,
    Typecheck,
    BuildDashboard,
    BuildExecutable,
    Archive(&'a std::path::Path),
    Install,
    Version,
    Help,
    LocalNoScan,
    StartHubNoScan,
    Dashboard,
    Assets,
    StopHub,
    Uninstall,
    CheckCleanup,
    Upload(&'a str),
    Publish {
        label: &'a str,
        commit: &'a str,
        prerelease: bool,
    },
    TestFormula(&'a str),
    PushFormula(&'a str),
}

pub type Runner<'a> = dyn FnMut(Step<'_>) -> Result<(), String> + 'a;

use super::{
    archive,
    catalog::{Version, eligible},
    manifest, platform,
};
use std::path::{Path, PathBuf};
use tokonomi_core::model::sha256_hex;

pub fn build_local(
    source: &Checkout<'_>,
    destination: &Path,
    run: &mut Runner<'_>,
) -> Result<PathBuf, String> {
    Version::parse(source.version)?;
    let path = destination.join(archive::filename(platform()?));
    run(Step::BuildDashboard)?;
    run(Step::BuildExecutable)?;
    run(Step::Archive(&path))?;
    if !path.is_file() {
        return Err("builder produced no archive".into());
    }
    Ok(path)
}

pub fn check(
    source: &Checkout<'_>,
    history: &[Release],
    run: &mut Runner<'_>,
) -> Result<(), String> {
    use Step::*;
    eligible(source.version, history)?;
    for step in [
        Rust,
        WebTests,
        Typecheck,
        BuildDashboard,
        BuildExecutable,
        Install,
    ] {
        run(step)?;
    }
    let result = (|| {
        for step in [Version, Help, LocalNoScan, StartHubNoScan] {
            run(step)?;
        }
        let assets = run(Dashboard).and_then(|()| run(Assets));
        assets.and(run(StopHub))
    })();
    result.and(run(Uninstall)).and(run(CheckCleanup))
}

fn publish(
    label: &str,
    commit: &str,
    prerelease: bool,
    run: &mut Runner<'_>,
) -> Result<(), String> {
    for platform in super::PLATFORMS {
        for file in [
            archive::filename(platform),
            manifest::metadata_name(platform),
            manifest::binary_name(platform),
        ] {
            run(Step::Upload(&file)).map_err(|e| format!("{label} upload {file}: {e}"))?;
        }
    }
    for name in ["SHA256SUMS", "SHA256SUMS.sig"] {
        run(Step::Upload(name)).map_err(|e| format!("{label} upload {name}: {e}"))?;
    }
    run(Step::Publish {
        label,
        commit,
        prerelease,
    })
}

pub fn publish_candidate(
    source: &Checkout<'_>,
    history: &[Release],
    release: &SignedRelease,
    signer: &dyn Signature,
    run: &mut Runner<'_>,
) -> Result<(), String> {
    eligible(source.version, history)?;
    let label = &release.packages.first().ok_or("missing candidate")?.label;
    if source.dirty
        || source.head != source.origin_main
        || label.split_once("-rc.").map(|p| p.0) != Some(source.version)
        || history.iter().any(|r| r.published && r.label == *label)
    {
        return Err(format!(
            "{label} requires a fresh label and clean origin/main checkout"
        ));
    }
    manifest::verify_all(release, label, source.head, signer)?;
    publish(label, source.head, true, run)
}

pub fn promote_packages(
    candidate: &Release,
    checks_passed: bool,
    history: &[Release],
    artifacts: &SignedRelease,
    signer: &dyn Signature,
) -> Result<SignedRelease, String> {
    let (target, _) = candidate
        .label
        .split_once("-rc.")
        .ok_or("expected an RC label")?;
    eligible(target, history)?;
    if !candidate.published
        || !checks_passed
        || !history
            .iter()
            .any(|r| r.published && r.label == candidate.label && r.commit == candidate.commit)
    {
        return Err("expected a published, tested candidate at the selected commit".into());
    }
    manifest::verify_all(artifacts, &candidate.label, &candidate.commit, signer)?;
    let executables: Vec<_> = artifacts
        .packages
        .iter()
        .map(|pkg| (pkg.platform.as_str(), pkg.executable.as_slice()))
        .collect();
    super::package(target, &candidate.commit, &executables, signer)
}

pub fn promote(
    candidate: &Release,
    checks_passed: bool,
    history: &[Release],
    artifacts: &SignedRelease,
    signer: &dyn Signature,
    run: &mut Runner<'_>,
) -> Result<SignedRelease, String> {
    let stable = promote_packages(candidate, checks_passed, history, artifacts, signer)?;
    let label = &stable.packages.first().ok_or("missing packages")?.label;
    let info = Release {
        label: label.clone(),
        commit: candidate.commit.clone(),
        url: format!("https://github.com/AryanK1511/tokonomi/releases/tag/v{label}"),
        published: true,
    };
    publish(label, &candidate.commit, false, run)?;
    update_tap(&info, &stable, None, signer, run).map_err(|e| {
        format!("Published {label}, Tap failed: {e}. Retry just release-homebrew {label}")
    })?;
    Ok(stable)
}

pub fn update_tap(
    stable: &Release,
    artifacts: &SignedRelease,
    installed_formula: Option<&str>,
    signer: &dyn Signature,
    run: &mut Runner<'_>,
) -> Result<(), String> {
    if let Some(body) = formula(stable, artifacts, installed_formula, signer)? {
        run(Step::TestFormula(&body))?;
        run(Step::PushFormula(&body))?;
    }
    Ok(())
}

pub fn formula(
    stable: &Release,
    artifacts: &SignedRelease,
    installed_formula: Option<&str>,
    signer: &dyn Signature,
) -> Result<Option<String>, String> {
    use std::fmt::Write;
    let label = &stable.label;
    let version = Version::parse(label)?;
    if !stable.published || !version.stable() {
        return Err("Tap requires a published stable release".into());
    }
    manifest::verify_all(artifacts, label, &stable.commit, signer)?;
    let mut body = format!(
        r#"class Tokonomi < Formula
  desc "Self-hosted dashboard for AI coding activity"
  homepage "https://github.com/AryanK1511/tokonomi"
  version "{label}"
  license "MIT"
"#
    );
    for (os, target) in [("macos", "macos"), ("linux", "linux")] {
        writeln!(body, "\n  on_{os} do").map_err(super::err)?;
        for (cpu, arch) in [("arm", "arm64"), ("intel", "x64")] {
            let platform = format!("{target}-{arch}");
            let pkg = artifacts
                .packages
                .iter()
                .find(|p| p.platform == platform)
                .ok_or("missing package")?;
            let name = archive::filename(&platform);
            let digest = sha256_hex(&pkg.archive);
            writeln!(
                body,
                r#"    on_{cpu} do
      url "https://github.com/AryanK1511/tokonomi/releases/download/v{label}/{name}"
      sha256 "{digest}"
    end"#
            )
            .map_err(super::err)?;
        }
        body.push_str("  end\n");
    }
    body.push_str(
        r##"
  def install
    bin.install "tokonomi"
    libexec.install "release.json"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/tokonomi --version")
  end
end
"##,
    );
    if let Some(existing) = installed_formula {
        if existing == body {
            return Ok(None);
        }
        let old = existing
            .lines()
            .find_map(|line| line.trim().strip_prefix("version \"")?.strip_suffix('"'))
            .ok_or("unknown formula version")?;
        if Version::parse(old)? >= version {
            return Err("refusing to replace same or newer Tap version".into());
        }
    }
    Ok(Some(body))
}
