use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
use tokonomi_store::TokonomiStore;
type TestResult = Result<(), Box<dyn std::error::Error>>;

fn isolated(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_tokonomi"));
    cmd.current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("CLAUDE_CONFIG_DIR", home)
        .env("PATH", home);
    if let Some(root) = std::env::var_os("SystemRoot") {
        cmd.env("SystemRoot", root);
    }
    cmd
}

// Covers: R-PLAN-1 R-PLAN-3
#[test]
fn chaining_is_explicit_and_forwards_even_unreadable_input() -> TestResult {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    let settings = home.join("settings.json");
    let original =
        json!({"model":"sonnet","statusLine":{"type":"command","command":"cat","padding":2}});
    fs::write(&settings, original.to_string())?;
    let run = |args: &[&str]| {
        isolated(home)
            .args(["integrations", "claude"])
            .args(args)
            .output()
    };
    assert!(!run(&["enable-usage"])?.status.success());
    assert_eq!(fs::read_to_string(&settings)?, original.to_string());
    assert!(run(&["enable-usage", "--chain"])?.status.success());
    let changed: Value = serde_json::from_slice(&fs::read(&settings)?)?;
    assert_eq!(
        changed["statusLine"]["command"],
        "tokonomi claude-statusline --forward | cat"
    );
    let reset = jiff::Timestamp::now().as_second() + 300;
    let sample = json!({"rate_limits":{"five_hour":{"used_percentage":41.25,"resets_at":reset}}});
    for input in [sample.to_string(), String::from("bad input\n")] {
        let mut child = isolated(home)
            .args(["claude-statusline", "--forward"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        child
            .stdin
            .take()
            .ok_or("stdin")?
            .write_all(input.as_bytes())?;
        let result = child.wait_with_output()?;
        assert!(result.status.success());
        assert_eq!(result.stdout, input.as_bytes());
    }
    assert!(run(&["disable-usage"])?.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&settings)?)?,
        original
    );
    let store = TokonomiStore::open(&home.join(".local/share/tokonomi/tokonomi.sqlite"))?;
    assert_eq!(store.plan_usage(reset)?[0].0.used_bps, 4125);
    Ok(())
}

// Covers: R-PLAN-2
#[cfg(unix)]
#[test]
fn refresh_requires_subscription_and_preserves_history_without_installing_hooks() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    let exe = home.join("claude");
    fs::write(
        &exe,
        r#"#!/bin/sh
if [ "$3" = auth ]; then
  echo '{"loggedIn":true,"authMethod":"claude.ai"}'
  exit
fi
printf '%s\n' "$@" > "$HOME/args"
echo "$STREAM"
"#,
    )?;
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o700))?;
    let reset = jiff::Timestamp::now().as_second() + 300;
    let stream = json!({"type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{"five_hour":{"utilization":0.41,"resetsAt":reset}}}});
    let refresh = || {
        let mut cmd = isolated(home);
        cmd.args(["integrations", "claude", "refresh"])
            .env("STREAM", stream.to_string());
        cmd
    };
    assert!(
        !refresh()
            .env("ANTHROPIC_API_KEY", "test")
            .output()?
            .status
            .success()
    );
    assert!(!home.join("args").exists());
    assert!(refresh().output()?.status.success());
    let args = fs::read_to_string(home.join("args"))?;
    for required in [
        "--restricted\n",
        "--no-session-persistence\n",
        "--tools\n\n",
        "--model\nhaiku\n",
        "--strict-mcp-config\n",
    ] {
        assert!(args.contains(required));
    }
    assert!(args.ends_with("Reply OK.\n"));
    assert!(!refresh().env("STREAM", "{}").output()?.status.success());
    assert!(!home.join("settings.json").exists());
    let store = TokonomiStore::open(&home.join(".local/share/tokonomi/tokonomi.sqlite"))?;
    let rows = store.plan_usage(reset)?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0.used_bps, 4100);
    Ok(())
}

// Covers: R-QRY-6
#[test]
fn query_help_lists_subscription_pagination() -> TestResult {
    let home = tempfile::tempdir()?;
    let out = isolated(home.path()).args(["query", "--help"]).output()?;
    assert!(out.status.success());
    assert!(
        String::from_utf8(out.stdout)?
            .contains("tokonomi query subscriptions [--limit <N>] [--offset <N>] [--json]")
    );
    Ok(())
}
