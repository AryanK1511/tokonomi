//! Candidate-to-stable repackaging and Homebrew formula generation.

use super::{
    Release, Signature, SignedRelease, archive,
    catalog::{Version, eligible},
    manifest,
};
use tokonomi_core::model::sha256_hex;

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

pub fn candidate_formula(
    candidate: &Release,
    artifacts: &SignedRelease,
    installed_formula: Option<&str>,
    signer: &dyn Signature,
) -> Result<Option<String>, String> {
    let version = Version::parse(&candidate.label)?;
    if !candidate.published || version.stable() {
        return Err("Tap requires a published release candidate".into());
    }
    render_formula(candidate, version, artifacts, installed_formula, signer)
}

pub fn formula(
    stable: &Release,
    artifacts: &SignedRelease,
    installed_formula: Option<&str>,
    signer: &dyn Signature,
) -> Result<Option<String>, String> {
    let version = Version::parse(&stable.label)?;
    if !stable.published || !version.stable() {
        return Err("Tap requires a published stable release".into());
    }
    render_formula(stable, version, artifacts, installed_formula, signer)
}

fn render_formula(
    release: &Release,
    version: Version,
    artifacts: &SignedRelease,
    installed_formula: Option<&str>,
    signer: &dyn Signature,
) -> Result<Option<String>, String> {
    use std::fmt::Write;
    let label = &release.label;
    manifest::verify_all(artifacts, label, &release.commit, signer)?;
    let (class, conflict) = if version.stable() {
        ("Tokonomi", "tokonomi-rc")
    } else {
        ("TokonomiRc", "tokonomi")
    };
    let mut body = format!(
        r#"class {class} < Formula
  desc "Self-hosted dashboard for AI coding activity"
  homepage "https://github.com/AryanK1511/tokonomi"
  version "{label}"
  license "MIT"
  conflicts_with "aryank1511/tap/{conflict}", because: "both install the tokonomi command"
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
    assert_match "tokonomi #{version} (", shell_output("#{bin}/tokonomi --version")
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
        let old = Version::parse(old)?;
        if old.stable() != version.stable() {
            return Err("refusing to switch Tap formula channels".into());
        }
        if old >= version {
            return Err("refusing to replace same or newer Tap version".into());
        }
    }
    Ok(Some(body))
}
