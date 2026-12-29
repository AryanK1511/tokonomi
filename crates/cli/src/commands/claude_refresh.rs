use serde_json::Value;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use tokonomi_core::model::Tool;
use tokonomi_store::PlanUsage;

const FAILED: &str = "Claude Code request failed. Check your connection and subscription sign-in.";
const MISSING: &str =
    "Install the native Claude Code CLI and sign in to the same subscription as Claude Desktop.";
const LIMITS: &str =
    "Claude Code returned no current plan windows. Check your subscription and update Claude Code.";

fn request(
    exe: &std::path::Path,
    dir: &std::path::Path,
    args: &[&str],
    timeout: Duration,
) -> Result<Vec<u8>, &'static str> {
    let mut command = Command::new(exe);
    command
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command.spawn().map_err(|_| MISSING)?;
    let out = child.stdout.take().ok_or(FAILED)?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = tx.send(out.take(1_048_576).read_to_end(&mut bytes).map(|_| bytes));
    });
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return Err(FAILED),
            Ok(None) if timeout.checked_sub(started.elapsed()).is_some() => {
                std::thread::sleep(Duration::from_millis(50))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Claude Code timed out. No reading was saved.");
            }
        }
    }
    rx.recv_timeout(timeout.saturating_sub(started.elapsed()))
        .map_err(|_| FAILED)?
        .map_err(|_| FAILED)
}

pub(super) fn read() -> Result<Vec<PlanUsage>, &'static str> {
    // Resolve only absolute installation directories, never a project-local executable.
    let name = if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    };
    let exe = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .chain(crate::config::home_dir().map(|h| h.join(".local/bin")))
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
        .ok_or(MISSING)?;
    if [
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_BASE_URL",
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_USE_VERTEX",
        "CLAUDE_CODE_USE_FOUNDRY",
    ]
    .iter()
    .any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty()))
    {
        return Err(
            "Use Claude Code with a Claude subscription, without API keys or provider overrides.",
        );
    }
    let dir = tempfile::tempdir().map_err(|_| FAILED)?;
    let auth: Value = serde_json::from_slice(&request(
        &exe,
        dir.path(),
        &["--setting-sources", "", "auth", "status", "--json"],
        Duration::from_secs(10),
    )?)
    .map_err(|_| MISSING)?;
    if auth["loggedIn"] != true || auth["authMethod"] != "claude.ai" {
        return Err(MISSING);
    }
    let stream = request(
        &exe,
        dir.path(),
        &[
            "--print",
            "--verbose",
            "--output-format",
            "stream-json",
            "--no-session-persistence",
            "--restricted",
            "--setting-sources",
            "",
            "--strict-mcp-config",
            "--tools",
            "",
            "--no-chrome",
            "--model",
            "haiku",
            "--system-prompt",
            "Reply only OK.",
            "Reply OK.",
        ],
        Duration::from_secs(45),
    )?;
    parse(&stream, jiff::Timestamp::now().as_second())
}

fn parse(stream: &[u8], now: i64) -> Result<Vec<PlanUsage>, &'static str> {
    let mut rows = Vec::new();
    for line in stream.split(|&b| b == b'\n') {
        let Ok(event) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        if event["type"] != "rate_limit_event" {
            continue;
        }
        let windows = &event["rate_limit_info"]["unifiedWindows"];
        for (key, minutes) in [("five_hour", 300), ("seven_day", 10080)] {
            let w = &windows[key];
            if let Some(u) = w["utilization"].as_f64()
                && (0.0..=1.0).contains(&u)
                && let Some(bps) =
                    tokonomi_core::pricing::parse_decimal_to_scaled_u64(&u.to_string(), 4)
                && let Ok(bps) = i64::try_from(bps)
                && let Some(reset) = w["resetsAt"].as_i64()
                && let Some(row) = PlanUsage::new(Tool::ClaudeCode, minutes, now, reset, bps)
            {
                rows.retain(|r: &PlanUsage| r.minutes != minutes);
                rows.push(row);
            }
        }
    }
    if rows.is_empty() {
        Err(LIMITS)
    } else {
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(unix)]
    fn failed_and_timed_out_processes_do_not_supply_readings()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let run =
            |cmd: &str, t| request(std::path::Path::new("/bin/sh"), dir.path(), &["-c", cmd], t);
        assert_eq!(
            run("echo payload; exit 1", Duration::from_secs(5)),
            Err(FAILED)
        );
        assert!(
            run("exec sleep 1", Duration::from_millis(10)).is_err_and(|s| s.contains("timed out"))
        );
        Ok(())
    }

    #[test]
    fn refresh_uses_only_valid_current_windows_and_keeps_zero() -> Result<(), &'static str> {
        let stream = br#"{"type":"assistant","rate_limit_info":{"unifiedWindows":{"five_hour":{"utilization":0.5,"resetsAt":150}}}}
{"type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{"five_hour":{"utilization":0,"resetsAt":150},"seven_day":{"utilization":0.4925,"resetsAt":700}}}}"#;
        let rows = parse(stream, 100)?;
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].used_bps, rows[1].used_bps), (0, 4925));
        assert_eq!(parse(stream, 150)?.len(), 1);
        assert!(parse(stream, 700).is_err());
        assert!(parse(br#"{"type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{"five_hour":{"utilization":42,"resetsAt":150}}}}"#,100).is_err());
        Ok(())
    }
}
