use super::{PLATFORMS, archive, catalog::Version, err};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::Path};
use tokonomi_core::model::sha256_hex;

#[derive(Debug)]
pub struct Package {
    pub label: String,
    pub platform: String,
    pub executable: Vec<u8>,
    pub metadata: Vec<u8>,
    pub archive: Vec<u8>,
}

#[derive(Debug)]
pub struct SignedRelease {
    pub packages: Vec<Package>,
    pub checksums: Vec<u8>,
    pub signature: Vec<u8>,
}

impl SignedRelease {
    pub fn load(dir: &Path, label: &str, trusted: &dyn Signature) -> Result<Self, String> {
        let read = |name: &str| fs::read(dir.join(name)).map_err(|e| format!("{name}: {e}"));
        let checksums = read("SHA256SUMS")?;
        let signature = read("SHA256SUMS.sig")?;
        let sums = check_sums(&checksums, &signature, label, trusted)?;
        let mut packages = Vec::new();
        for platform in PLATFORMS {
            let archive = read(&archive::filename(platform))?;
            let metadata = read(&metadata_name(platform))?;
            let executable = verified_executable(&sums, label, platform, &archive, &metadata)?;
            packages.push(Package {
                label: label.into(),
                platform: platform.into(),
                executable,
                archive,
                metadata,
            });
        }
        Ok(Self {
            packages,
            checksums,
            signature,
        })
    }
}

pub trait Signature {
    fn sign(&self, bytes: &[u8]) -> Result<Vec<u8>, String>;
    fn verify(&self, bytes: &[u8], signature: &[u8]) -> bool;
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Metadata {
    pub label: String,
    pub platform: String,
    pub commit: String,
    pub sha256: String,
}

impl Metadata {
    pub(super) fn parse(bytes: &[u8], platform: &str) -> Result<Self, String> {
        let meta: Self = serde_json::from_slice(bytes).map_err(err)?;
        Version::parse(&meta.label)?;
        if meta.platform != platform
            || !valid_hash(&meta.commit, 40)
            || !valid_hash(&meta.sha256, 64)
        {
            return Err("invalid release metadata".into());
        }
        Ok(meta)
    }
}

fn valid_hash(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn metadata_name(platform: &str) -> String {
    format!("tokonomi-{platform}.release.json")
}
pub fn binary_name(platform: &str) -> String {
    format!("tokonomi-{platform}.bin")
}

pub(super) fn check_sums<'a>(
    bytes: &'a [u8],
    sig: &[u8],
    label: &str,
    trusted: &dyn Signature,
) -> Result<BTreeMap<&'a str, &'a str>, String> {
    Version::parse(label)?;
    if sig.is_empty() || !trusted.verify(bytes, sig) {
        return Err("invalid release signature".into());
    }
    let mut lines = std::str::from_utf8(bytes).map_err(err)?.lines();
    if lines.next() != Some(&format!("# tokonomi {label}")) {
        return Err("unexpected release label".into());
    }
    let mut sums = BTreeMap::new();
    for line in lines {
        let (digest, name) = line.split_once("  ").ok_or("malformed checksum")?;
        if !valid_hash(digest, 64) || sums.insert(name, digest).is_some() {
            return Err("invalid or duplicate checksum".into());
        }
    }
    if sums.len() != PLATFORMS.len() * 3
        || PLATFORMS.iter().any(|p| {
            [archive::filename(p), metadata_name(p), binary_name(p)]
                .iter()
                .any(|n| !sums.contains_key(n.as_str()))
        })
    {
        return Err("incomplete release manifest".into());
    }
    Ok(sums)
}

pub(super) fn matches_digest(
    sums: &BTreeMap<&str, &str>,
    name: &str,
    bytes: &[u8],
) -> Result<(), String> {
    if sums.get(name).copied() != Some(sha256_hex(bytes).as_str()) {
        return Err(format!("checksum mismatch: {name}"));
    }
    Ok(())
}

pub fn package(
    label: &str,
    commit: &str,
    executables: &[(&str, &[u8])],
    signer: &dyn Signature,
) -> Result<SignedRelease, String> {
    use std::fmt::Write;
    Version::parse(label)?;
    if !valid_hash(commit, 40) || executables.len() != PLATFORMS.len() {
        return Err("expected a full commit and five executables".into());
    }
    let mut packages = Vec::new();
    let mut sums = format!("# tokonomi {label}\n");
    for platform in PLATFORMS {
        let (_, bytes) = executables
            .iter()
            .find(|(p, b)| *p == platform && !b.is_empty())
            .ok_or_else(|| format!("missing {platform}"))?;
        let metadata = serde_json::to_vec(&Metadata {
            label: label.into(),
            commit: commit.into(),
            platform: platform.into(),
            sha256: sha256_hex(bytes),
        })
        .map_err(err)?;
        let archive = archive::pack(platform, bytes, &metadata)?;
        for (name, data) in [
            (archive::filename(platform), archive.as_slice()),
            (metadata_name(platform), &metadata),
            (binary_name(platform), *bytes),
        ] {
            writeln!(sums, "{}  {name}", sha256_hex(data)).map_err(err)?;
        }
        packages.push(Package {
            label: label.into(),
            platform: platform.into(),
            executable: bytes.to_vec(),
            metadata,
            archive,
        });
    }
    let checksums = sums.into_bytes();
    let signature = signer.sign(&checksums)?;
    check_sums(&checksums, &signature, label, signer)?;
    Ok(SignedRelease {
        packages,
        checksums,
        signature,
    })
}

// The .bin entry authenticates the archive member, even for older releases
// that also published a loose copy of the executable.
fn verified_executable(
    sums: &BTreeMap<&str, &str>,
    label: &str,
    platform: &str,
    archive: &[u8],
    metadata: &[u8],
) -> Result<Vec<u8>, String> {
    matches_digest(sums, &archive::filename(platform), archive)?;
    matches_digest(sums, &metadata_name(platform), metadata)?;
    let meta = Metadata::parse(metadata, platform)?;
    let name = binary_name(platform);
    if meta.label != label || sums.get(name.as_str()).copied() != Some(&meta.sha256) {
        return Err("inconsistent release metadata".into());
    }
    let (bin, json) = archive::unpack(platform, archive)?;
    matches_digest(sums, &name, &bin)?;
    if json != metadata {
        return Err("archive does not match its signed metadata".into());
    }
    Ok(bin)
}

pub fn verify_package(
    release: &SignedRelease,
    label: &str,
    platform: &str,
    trusted: &dyn Signature,
) -> Result<(), String> {
    let sums = check_sums(&release.checksums, &release.signature, label, trusted)?;
    let mut packages = release.packages.iter().filter(|p| p.platform == platform);
    let pkg = packages.next().ok_or("missing platform")?;
    if packages.next().is_some() || pkg.label != label {
        return Err("ambiguous package".into());
    }
    if verified_executable(&sums, label, platform, &pkg.archive, &pkg.metadata)? != pkg.executable {
        return Err("archive does not match its signed metadata".into());
    }
    Ok(())
}

pub(super) fn verify_all(
    release: &SignedRelease,
    label: &str,
    commit: &str,
    trusted: &dyn Signature,
) -> Result<(), String> {
    if release.packages.len() != PLATFORMS.len() {
        return Err("incomplete platform set".into());
    }
    for pkg in &release.packages {
        verify_package(release, label, &pkg.platform, trusted)?;
        if Metadata::parse(&pkg.metadata, &pkg.platform)?.commit != commit {
            return Err("candidate commit mismatch".into());
        }
    }
    Ok(())
}
