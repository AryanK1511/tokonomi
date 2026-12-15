use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Release {
    pub label: String,
    pub commit: String,
    pub url: String,
    pub published: bool,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
enum Stage {
    Candidate(u64),
    Stable,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
pub(super) struct Version([u64; 3], Stage);

fn number(s: &str) -> Option<u64> {
    if s.starts_with('0') && s.len() > 1 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

impl Version {
    pub(super) fn parse(label: &str) -> Result<Self, String> {
        let invalid = || format!("invalid version: {label}");
        let (base, stage) = match label.split_once("-rc.") {
            Some((base, n)) => (
                base,
                Stage::Candidate(number(n).filter(|n| *n > 0).ok_or_else(invalid)?),
            ),
            None => (label, Stage::Stable),
        };
        let mut parts = base.split('.');
        let mut nums = [0; 3];
        for value in &mut nums {
            *value = parts.next().and_then(number).ok_or_else(invalid)?;
        }
        if parts.next().is_some() {
            return Err(invalid());
        }
        Ok(Self(nums, stage))
    }
    pub(super) fn stable(self) -> bool {
        self.1 == Stage::Stable
    }
}

fn published(history: &[Release]) -> impl Iterator<Item = (Version, &Release)> {
    history
        .iter()
        .filter(|r| r.published)
        .filter_map(|r| Some((Version::parse(&r.label).ok()?, r)))
}

pub fn select(history: &[Release], selector: Option<&str>) -> Result<String, String> {
    let latest = published(history).max_by_key(|(v, _)| *v);
    match selector.unwrap_or("stable") {
        "stable" => published(history)
            .filter(|(v, _)| v.stable())
            .max_by_key(|(v, _)| *v)
            .map(|(_, r)| r.label.clone())
            .ok_or_else(|| {
                "No stable release. Request rc explicitly with --channel rc or -Channel rc.".into()
            }),
        "rc" => latest
            .filter(|(v, _)| !v.stable())
            .map(|(_, r)| r.label.clone())
            .ok_or_else(|| "No active rc release".into()),
        label => {
            let exact = Version::parse(label)?;
            published(history)
                .find(|(v, _)| *v == exact)
                .map(|(_, r)| r.label.clone())
                .ok_or_else(|| format!("unavailable release: {label}"))
        }
    }
}

pub(super) fn eligible(target: &str, history: &[Release]) -> Result<(), String> {
    let v = Version::parse(target)?;
    if !v.stable() || published(history).any(|(other, _)| other.stable() && other >= v) {
        return Err(format!(
            "expected a stable target above all published stable releases: {target}"
        ));
    }
    Ok(())
}

pub fn installer_bin(
    platform: &str,
    home: &Path,
    local_app_data: &Path,
) -> Result<PathBuf, String> {
    if !super::PLATFORMS.contains(&platform) {
        return Err(format!("unsupported platform: {platform}"));
    }
    if platform == "windows-x64" {
        Ok(local_app_data.join("Tokonomi/bin/tokonomi.exe"))
    } else {
        Ok(home.join(".local/bin/tokonomi"))
    }
}
