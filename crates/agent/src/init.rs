use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use jiff::Timestamp;
use serde_json::Value;
use tokonomi_core::config::{TokonomiConfig, default_tokonomi_config_json, parse_tokonomi_config};

use crate::config::default_source_dirs;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum CreateOutcome {
    Created,
    AlreadyExists,
}

pub fn build_initial_config(home: &Path) -> TokonomiConfig {
    parse_tokonomi_config(&initial_config_json(home)).unwrap_or_default()
}

pub fn initial_config_json(home: &Path) -> String {
    let dirs = default_source_dirs(home);
    let list = |paths: &[PathBuf]| serde_json::to_string(paths).unwrap_or_else(|_| "[]".into());
    let sources = format!(
        "{{\n    \"claude_code\": {{ \"enabled\": true, \"projects_dirs\": {} }},\n    \"codex\": {{ \"enabled\": true, \"sessions_dirs\": {} }},\n    \"antigravity\": {{ \"enabled\": true, \"conversations_dirs\": {} }}\n  }}",
        list(&dirs.claude_projects_dirs),
        list(&dirs.codex_sessions_dirs),
        list(&dirs.antigravity_dirs),
    );
    let subscriptions: Vec<String> = [
        claude_plan(home).map(|p| ("anthropic", p)),
        codex_plan(home).map(|p| ("openai", p)),
    ]
    .into_iter()
    .flatten()
    .map(|(provider, plan)| format!("{{ \"provider\": \"{provider}\", \"plan\": \"{plan}\" }}"))
    .collect();
    let db_path = home.join(".local/share/tokonomi/tokonomi.sqlite");
    default_tokonomi_config_json()
        .replacen(
            "\"db_path\": null",
            &format!(
                "\"db_path\": {}",
                serde_json::to_string(&db_path).unwrap_or_else(|_| "null".into())
            ),
            1,
        )
        .replacen("\"sources\": {}", &format!("\"sources\": {sources}"), 1)
        .replacen(
            "\"subscriptions\": []",
            &format!("\"subscriptions\": [{}]", subscriptions.join(", ")),
            1,
        )
}

pub fn create_config_no_clobber(path: &Path, contents: &str) -> std::io::Result<CreateOutcome> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut tmp_name = path.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(format!(
        ".tmp-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let tmp = dir.join(tmp_name);
    std::fs::write(&tmp, contents)?;
    let linked = std::fs::hard_link(&tmp, path);
    let _ = std::fs::remove_file(&tmp);
    match linked {
        Ok(()) => Ok(CreateOutcome::Created),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(CreateOutcome::AlreadyExists),
        Err(e) => Err(e),
    }
}

fn normalized(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_lowercase()
}

fn claude_plan(home: &Path) -> Option<&'static str> {
    let text = std::fs::read_to_string(home.join(".claude.json")).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let account = value.get("oauthAccount")?;
    let tier = normalized(account.get("organizationRateLimitTier"));
    let tier_is = |t: &str| tier == t || tier.ends_with(&format!("_{t}"));
    match normalized(account.get("organizationType")).as_str() {
        "claude_pro" => Some("pro"),
        "claude_max" if tier_is("max_5x") => Some("max"),
        "claude_max" if tier_is("max_20x") => Some("ultra"),
        _ => None,
    }
}

fn codex_plan(home: &Path) -> Option<&'static str> {
    let mut latest: Option<(Timestamp, String)> = None;
    for file in jsonl_files(&home.join(".codex").join("sessions")) {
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
    match latest?.1.as_str() {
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
    Some((at, normalized(Some(plan))))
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
                Ok(t) if t.is_file() && path.extension().is_some_and(|e| e == "jsonl") => {
                    out.push(path);
                }
                _ => {}
            }
        }
    }
    out
}
