use crate::config::plan_label;
use jiff::Timestamp;
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(crate) fn detect(home: &Path) -> Option<&'static str> {
    let mut latest: Option<(Timestamp, String)> = None;
    for file in jsonl_files(&home.join(super::manifest::MANIFEST.defaults.first()?)) {
        let Ok(bytes) = std::fs::read(&file) else {
            continue;
        };
        for line in bytes.split(|b| *b == b'\n') {
            let Some((at, plan)) = token_count_plan(line) else {
                continue;
            };
            if latest.as_ref().is_none_or(|(best, _)| at > *best) {
                latest = Some((at, plan));
            }
        }
    }
    canonical_plan(&latest?.1)
}

pub(super) fn canonical_plan(label: &str) -> Option<&'static str> {
    match label {
        "free" => Some("free"),
        "go" => Some("go"),
        "plus" => Some("plus"),
        "business" | "team" => Some("business"),
        "prolite" => Some("pro_100"),
        _ => None,
    }
}

fn token_count_plan(line: &[u8]) -> Option<(Timestamp, String)> {
    let line = std::str::from_utf8(line).ok()?;
    if !line.contains("token_count") {
        return None;
    }
    let value: Value = serde_json::from_str(line).ok()?;
    let payload = value.get("payload")?;
    if payload.get("type")?.as_str()? != "token_count" {
        return None;
    }
    let plan = payload.get("rate_limits")?.get("plan_type")?;
    let at: Timestamp = value.get("timestamp")?.as_str()?.parse().ok()?;
    Some((at, plan_label(Some(plan))))
}

fn jsonl_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(t) if t.is_dir() => stack.push(path),
                Ok(t) if t.is_file() && crate::reader::jsonl(&path) => {
                    out.push(path);
                }
                _ => {}
            }
        }
    }
    out
}
