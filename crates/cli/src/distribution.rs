//! Maintainer-side artifact preparation. No GitHub credentials or network access.
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::{rand::SystemRandom, signature};
use std::{env, fs, path::Path};
use tokonomi_cli::release::{
    self, PLATFORMS, Release, Signature, SignedRelease, Trusted, publication,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
struct Signer;
impl Signature for Signer {
    fn sign(&self, bytes: &[u8]) -> std::result::Result<Vec<u8>, String> {
        let secret = env::var("TOKONOMI_SIGNING_KEY").map_err(|_| "missing signing key")?;
        let der = STANDARD
            .decode(secret.trim())
            .map_err(|_| "malformed signing key")?;
        let key = signature::RsaKeyPair::from_pkcs8(&der).map_err(|_| "expected PKCS#8 RSA key")?;
        let mut sig = vec![0; key.public().modulus_len()];
        key.sign(
            &signature::RSA_PKCS1_SHA256,
            &SystemRandom::new(),
            bytes,
            &mut sig,
        )
        .map_err(|_| "signing failed")?;
        Ok(sig)
    }
    fn verify(&self, bytes: &[u8], sig: &[u8]) -> bool {
        Trusted.verify(bytes, sig)
    }
}

fn save(out: &Path, artifacts: &SignedRelease, label: &str, trusted: &dyn Signature) -> Result<()> {
    if artifacts.packages.len() != PLATFORMS.len() {
        return Err("incomplete platform set".into());
    }
    for platform in PLATFORMS {
        release::verify_package(artifacts, label, platform, trusted)?;
    }
    fs::create_dir(out)?;
    for pkg in &artifacts.packages {
        let p = &pkg.platform;
        fs::write(out.join(release::filename(p)), &pkg.archive)?;
        fs::write(out.join(release::metadata_name(p)), &pkg.metadata)?;
    }
    fs::write(out.join("SHA256SUMS"), &artifacts.checksums)?;
    fs::write(out.join("SHA256SUMS.sig"), &artifacts.signature)?;
    Ok(())
}

fn main() -> Result<()> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let [mode, label, commit, input, output] = args.as_slice() else {
        return Err("expected mode label commit input output".into());
    };
    let input = Path::new(input);
    let out = Path::new(output);
    let source = Release {
        label: label.clone(),
        commit: commit.clone(),
        url: format!("https://github.com/AryanK1511/tokonomi/releases/tag/v{label}"),
        published: true,
    };
    match mode.as_str() {
        "rc" => {
            let files = PLATFORMS
                .into_iter()
                .map(|p| fs::read(input.join(release::binary_name(p))))
                .collect::<std::io::Result<Vec<_>>>()?;
            let executables = PLATFORMS
                .into_iter()
                .zip(files.iter().map(Vec::as_slice))
                .collect::<Vec<_>>();
            save(
                out,
                &release::package(label, commit, &executables, &Signer)?,
                label,
                &Trusted,
            )
        }
        "promote" => {
            let old = SignedRelease::load(input, label, &Trusted)?;
            let target = label.split_once("-rc.").ok_or("expected candidate")?.0;
            let stable = publication::promote_packages(
                &source,
                true,
                std::slice::from_ref(&source),
                &old,
                &Signer,
            )?;
            save(out, &stable, target, &Trusted)
        }
        "formula" => {
            let existing = match fs::read_to_string(out) {
                Ok(s) => Some(s),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(e.into()),
            };
            let render = if out.file_name().is_some_and(|name| name == "tokonomi-rc.rb") {
                publication::candidate_formula
            } else {
                publication::formula
            };
            if let Some(body) = render(
                &source,
                &SignedRelease::load(input, label, &Trusted)?,
                existing.as_deref(),
                &Trusted,
            )? {
                fs::write(out, body)?;
            }
            Ok(())
        }
        _ => Err("unknown release mode".into()),
    }
}

#[cfg(test)]
#[path = "../tests/release/support.rs"]
mod support;

#[cfg(test)]
mod tests {
    use super::*;
    use support::{COMMIT, TestSigner, candidate};

    const LABEL: &str = "0.1.0-rc.2";
    const TRUST: TestSigner = TestSigner("trusted");

    // Covers: R-REL-7, R-REL-8, INV-8
    #[test]
    fn published_files_suffice_for_repackaging_and_homebrew() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("candidate");
        let original = candidate(LABEL)?;
        save(&dir, &original, LABEL, &TRUST)?;
        assert_eq!(fs::read_dir(&dir)?.count(), 12);
        for platform in PLATFORMS {
            assert!(!dir.join(release::binary_name(platform)).exists());
        }
        let source = Release {
            label: LABEL.into(),
            commit: COMMIT.into(),
            url: String::new(),
            published: true,
        };
        let stable = publication::promote_packages(
            &source,
            true,
            std::slice::from_ref(&source),
            &SignedRelease::load(&dir, LABEL, &TRUST)?,
            &TRUST,
        )?;
        let dir = tmp.path().join("stable");
        let target = Release {
            label: "0.1.0".into(),
            ..source
        };
        save(&dir, &stable, &target.label, &TRUST)?;
        assert_eq!(fs::read_dir(&dir)?.count(), 12);
        let loaded = SignedRelease::load(&dir, &target.label, &TRUST)?;
        let formula =
            publication::formula(&target, &loaded, None, &TRUST)?.ok_or("missing formula")?;
        for (before, after) in original.packages.iter().zip(&loaded.packages) {
            assert_eq!(before.executable, after.executable);
            assert_eq!(before.platform, after.platform);
            if !after.platform.starts_with("windows") {
                assert!(formula.contains(&tokonomi_core::model::sha256_hex(&after.archive)));
            }
        }
        Ok(())
    }

    // Covers: R-REL-8, R-REL-35, R-REL-36
    #[test]
    fn loading_authenticates_before_unpacking_and_ignores_legacy_copies() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("candidate");
        let original = candidate(LABEL)?;
        save(&dir, &original, LABEL, &TRUST)?;
        for p in PLATFORMS {
            fs::write(dir.join(release::binary_name(p)), b"untrusted copy")?;
        }
        let loaded = SignedRelease::load(&dir, LABEL, &TRUST)?;
        for pkg in loaded.packages {
            assert_eq!(pkg.executable, pkg.platform.as_bytes());
        }
        let load_error = |key: &TestSigner| SignedRelease::load(&dir, LABEL, key).err();
        let metadata = release::metadata_name(PLATFORMS[0]);
        fs::write(dir.join(&metadata), b"{}")?;
        assert_eq!(
            load_error(&TRUST),
            Some(format!("checksum mismatch: {metadata}"))
        );
        fs::write(dir.join(metadata), &original.packages[0].metadata)?;
        let name = release::filename(PLATFORMS[0]);
        fs::write(dir.join(&name), b"invalid archive")?;
        assert_eq!(
            load_error(&TestSigner("other")),
            Some("invalid release signature".into())
        );
        assert_eq!(
            load_error(&TRUST),
            Some(format!("checksum mismatch: {name}"))
        );
        fs::remove_file(dir.join(name))?;
        assert!(load_error(&TRUST).is_some());
        Ok(())
    }
}
