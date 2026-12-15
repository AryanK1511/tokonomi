//! Maintainer-side artifact preparation. No GitHub credentials or network access.
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::{rand::SystemRandom, signature};
use std::{env, fs, path::Path};
use tokonomi_cli::release::{
    self, PLATFORMS, Package, Release, Signature, SignedRelease, Trusted, publication,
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

fn load(dir: &Path, label: &str) -> Result<SignedRelease> {
    let mut packages = Vec::new();
    for p in PLATFORMS {
        packages.push(Package {
            label: label.into(),
            platform: p.into(),
            executable: fs::read(dir.join(release::binary_name(p)))?,
            archive: fs::read(dir.join(release::filename(p)))?,
            metadata: fs::read(dir.join(release::metadata_name(p)))?,
        });
    }
    Ok(SignedRelease {
        packages,
        checksums: fs::read(dir.join("SHA256SUMS"))?,
        signature: fs::read(dir.join("SHA256SUMS.sig"))?,
    })
}

fn save(out: &Path, artifacts: &SignedRelease, label: &str) -> Result<()> {
    fs::create_dir(out)?;
    for pkg in &artifacts.packages {
        let p = &pkg.platform;
        release::verify_package(artifacts, label, p, &Trusted)?;
        fs::write(out.join(release::binary_name(p)), &pkg.executable)?;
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
            )
        }
        "promote" => {
            let old = load(input, label)?;
            let target = label.split_once("-rc.").ok_or("expected candidate")?.0;
            let stable = publication::promote_packages(
                &source,
                true,
                std::slice::from_ref(&source),
                &old,
                &Signer,
            )?;
            save(out, &stable, target)
        }
        "formula" => {
            let existing = match fs::read_to_string(out) {
                Ok(s) => Some(s),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(e.into()),
            };
            if let Some(body) =
                publication::formula(&source, &load(input, label)?, existing.as_deref(), &Trusted)?
            {
                fs::write(out, body)?;
            }
            Ok(())
        }
        _ => Err("unknown release mode".into()),
    }
}
