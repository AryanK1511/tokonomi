use std::fmt::Write;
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

pub fn listing(history: &[Release]) -> String {
    let mut rows: Vec<_> = published(history).collect();
    rows.sort_by_key(|(v, _)| std::cmp::Reverse(*v));
    let mut output = String::new();
    let stable = select(history, None).ok();
    let rc = select(history, Some("rc")).ok();
    for (v, r) in rows {
        let (channel, active) = if v.stable() {
            ("stable", &stable)
        } else {
            ("rc", &rc)
        };
        let marker = if active.as_ref() == Some(&r.label) {
            "*"
        } else {
            " "
        };
        let _ = writeln!(
            output,
            "{marker} {channel} {} {} {}",
            r.label, r.commit, r.url
        );
    }
    output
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

pub fn reserve_candidate(
    version: &str,
    commit: &str,
    history: &[Release],
    reservations: &mut Vec<Release>,
    retry: Option<&str>,
) -> Result<String, String> {
    eligible(version, history)?;
    let prefix = format!("{version}-rc.");
    if let Some(label) = retry {
        if !Version::parse(label)?.stable()
            && label.starts_with(&prefix)
            && !history.iter().any(|r| r.published && r.label == label)
            && reservations
                .iter()
                .any(|r| r.label == label && !r.published && r.commit == commit)
        {
            return Ok(label.into());
        }
        return Err("retry requires an unpublished reservation at the original commit".into());
    }
    let next = history
        .iter()
        .chain(reservations.iter())
        .filter_map(|r| number(r.label.strip_prefix(&prefix)?))
        .max()
        .unwrap_or(0)
        .checked_add(1)
        .ok_or("RC number exhausted")?;
    let label = format!("{prefix}{next}");
    reservations.push(Release {
        label: label.clone(),
        commit: commit.into(),
        published: false,
        url: String::new(),
    });
    Ok(label)
}

pub fn installer_target(
    args: &[&str],
    platform: &str,
    home: &Path,
    local_app_data: &Path,
) -> Result<(PathBuf, String), String> {
    if !super::PLATFORMS.contains(&platform) {
        return Err(format!("unsupported platform: {platform}"));
    }
    let (channel, version, bin) = if platform == "windows-x64" {
        (
            "-Channel",
            "-Version",
            local_app_data.join("Tokonomi/bin/tokonomi.exe"),
        )
    } else {
        ("--channel", "--version", home.join(".local/bin/tokonomi"))
    };
    let target = match args {
        [] => "stable",
        [key, value] if *key == version => {
            Version::parse(value)?;
            value
        }
        [key, value] if *key == channel && matches!(*value, "stable" | "rc") => value,
        _ => return Err(format!("expected {channel} stable|rc or {version} <label>")),
    };
    Ok((bin, target.to_string()))
}
