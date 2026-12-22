use crate::cli::CliError;
use crate::config::{ConfigError, default_config_path, default_db_path, home_dir, load_config};
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use tokonomi_core::model::Tool;
use tokonomi_store::TokonomiStore;

fn invalid(s: &str) -> CliError {
    CliError::Args(s.to_owned())
}

pub(crate) fn run(args: &[String], now: jiff::Timestamp) -> Result<String, CliError> {
    let (args, path) = match args {
        [prefix @ .., flag, file] if flag == "--config" => (prefix, Some(Path::new(file))),
        _ => (args, None),
    };
    if matches!(args,[name, op] if name=="claude" && op=="refresh") {
        let cfg = load_config(path, &default_config_path())?;
        if !cfg.sources.enabled(Tool::ClaudeCode) {
            return Err(invalid("Enable the Claude Code source in Tokonomi first"));
        }
        let store = TokonomiStore::open(&cfg.db_path.unwrap_or_else(default_db_path))?;
        let samples = super::claude_refresh::read().map_err(invalid)?;
        store.record_plan_usage(&samples)?;
        return Ok(super::statusline::display(&samples));
    }
    if let [op, id, n, opts @ ..] = args
        && op == "profile"
    {
        let tool = id.parse::<Tool>().map_err(|_| invalid("Invalid tool"))?;
        let slot = n
            .parse::<u8>()
            .map_err(|_| invalid("Expected a profile number from 0 to 99"))?;
        let sync = matches!(opts,[flag] if flag=="--sync");
        if !matches!(tool, Tool::ClaudeCode | Tool::Codex) || (!opts.is_empty() && !sync) {
            return Err(invalid(
                "Use claude_code or codex and a profile from 1 to 99. Profile 0 is local only.",
            ));
        }
        let cfg = load_config(path, &default_config_path())?;
        TokonomiStore::open(&cfg.db_path.unwrap_or_else(default_db_path))?.select_profile(
            tool,
            slot,
            now.as_second(),
            sync,
        )?;
        return Ok(format!(
            "{} profile {slot} selected for new readings. Agent sync {}.",
            tool.as_str(),
            if sync { "requested" } else { "off" }
        ));
    }
    let [name, op, opts @ ..] = args else {
        return Err(invalid("See tokonomi integrations --help"));
    };
    let chain = matches!(opts,[flag] if flag=="--chain");
    if name != "claude"
        || (!opts.is_empty() && !chain)
        || ((chain || path.is_some()) && op != "enable-usage")
    {
        return Err(invalid("See tokonomi integrations claude --help"));
    }
    let dir = claude_dir()
        .ok_or_else(|| invalid("Claude settings require an absolute home directory"))?;
    let mut cmd = String::from("tokonomi claude-statusline");
    if chain {
        cmd.push_str(" --forward");
    }
    if let Some(p) = path {
        let p = p.canonicalize().map_err(ConfigError::Io)?;
        let file = p
            .to_str()
            .ok_or_else(|| invalid("Expected a UTF-8 config path"))?
            .trim_start_matches(r"\\?\")
            .replace('\\', "/");
        if file.contains(['"', '\n', '\r', '$', '\x60', '%', '!']) {
            return Err(invalid(
                "Choose a config path without shell expansion characters",
            ));
        }
        cmd.push_str(&format!(" --config \"{file}\""));
    }
    if op == "enable-usage" {
        let cfg = load_config(path, &default_config_path())?;
        if !cfg.sources.enabled(Tool::ClaudeCode) {
            return Err(invalid("Enable the Claude Code source in Tokonomi first"));
        }
    }
    update(&dir.join("settings.json"), op, &cmd, chain)
}

fn claude_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|p| p.join(".claude")))
        .filter(|p| p.is_absolute())
}

#[cfg(feature = "hub")]
pub(crate) fn local_setup(enable: bool) -> &'static str {
    let Some(dir) = claude_dir().filter(|p| p.is_dir()) else {
        return "manual";
    };
    let path = dir.join("settings.json");
    let cmd = "tokonomi claude-statusline";
    match update(&path, "probe", cmd, false).as_deref() {
        Ok("configured") => "configured",
        Ok("existing") => "existing",
        Ok("disabled") => "disabled",
        Ok("available") if !enable => "available",
        Ok("available") => match update(&path, "enable-usage", cmd, false) {
            Ok(_) => "configured",
            Err(_) => "unavailable",
        },
        _ => "unavailable",
    }
}

fn update(file: &Path, op: &str, cmd: &str, chain: bool) -> Result<String, CliError> {
    let read = || match std::fs::read(file) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(ConfigError::Io(e)),
    };
    let before = read()?;
    let mut settings: Value = serde_json::from_slice(before.as_deref().unwrap_or(b"{}"))
        .map_err(|_| invalid("Invalid Claude settings. No changes made."))?;
    let obj = settings
        .as_object_mut()
        .ok_or_else(|| invalid("Expected a Claude settings object"))?;
    let line = obj.get("statusLine");
    let current = line.and_then(|l| l["command"].as_str()).unwrap_or_default();
    let managed = current == "tokonomi claude-statusline"
        || current.starts_with("tokonomi claude-statusline ");
    let prefix = format!("{cmd} | ");
    match op {
        "probe" => {
            return Ok(if obj.get("disableAllHooks") == Some(&Value::Bool(true)) {
                "disabled"
            } else if managed {
                "configured"
            } else if line.is_some() {
                "existing"
            } else {
                "available"
            }
            .into());
        }
        "status" => {
            return Ok(if managed {
                "Tokonomi status line configured"
            } else if line.is_some() {
                "Existing status line preserved"
            } else {
                "No user status line configured"
            }
            .into());
        }
        "enable-usage" => {
            if obj.get("disableAllHooks") == Some(&Value::Bool(true)) {
                return Err(invalid(
                    "Claude hooks are disabled. Settings left unchanged.",
                ));
            }
            if current == cmd || (chain && current.starts_with(&prefix)) {
                return Ok("Already configured".into());
            }
            if line.is_some() {
                if !chain
                    || managed
                    || current.trim().is_empty()
                    || line.is_none_or(|l| l["type"] != "command")
                {
                    return Err(invalid(
                        "Existing status line left unchanged. Use --chain only for a simple command, or pass a copy of the input from your script.",
                    ));
                }
                // Do not change the precedence or input of a shell pipeline or compound command.
                if !current
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b" _./:~-'\"".contains(&b))
                    || current.trim_start().starts_with('-')
                {
                    return Err(invalid(
                        "Complex status line left unchanged. Pass a copy of its JSON input to tokonomi claude-statusline from your script.",
                    ));
                }
                let next = format!("{prefix}{current}");
                settings["statusLine"]["command"] = json!(next);
            } else {
                if chain {
                    return Err(invalid("No existing command to chain. Omit --chain."));
                }
                obj.insert("statusLine".into(), json!({"type":"command","command":cmd}));
            }
        }
        "disable-usage" => {
            if !managed {
                return Ok("No Tokonomi status line to remove. Settings unchanged.".into());
            }
            let (head, tail) = current
                .split_once(" | ")
                .map_or((current, None), |(a, b)| (a, Some(b)));
            let chained = head.starts_with("tokonomi claude-statusline --forward");
            let base = if chained {
                "tokonomi claude-statusline --forward"
            } else {
                "tokonomi claude-statusline"
            };
            let suffix = head.strip_prefix(base).unwrap_or(head);
            if !(suffix.is_empty()
                || (suffix.starts_with(" --config \"")
                    && suffix.ends_with('"')
                    && suffix.matches('"').count() == 2))
                || chained != tail.is_some()
            {
                return Err(invalid(
                    "Status line edited outside Tokonomi. Settings left unchanged.",
                ));
            }
            if let Some(original) = tail {
                let restored = json!(original);
                settings["statusLine"]["command"] = restored;
            } else if line == Some(&json!({"type":"command","command":current})) {
                obj.remove("statusLine");
            } else {
                return Err(invalid(
                    "Status line edited outside Tokonomi. Settings left unchanged.",
                ));
            }
        }
        _ => return Err(invalid("See tokonomi integrations claude --help")),
    }
    let parent = file
        .parent()
        .ok_or_else(|| invalid("Invalid settings directory"))?;
    std::fs::create_dir_all(parent).map_err(ConfigError::Io)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(ConfigError::Io)?;
    if let Ok(meta) = file.symlink_metadata() {
        if !meta.is_file() {
            return Err(invalid("Refusing to replace a symlink or special file"));
        }
        temp.as_file()
            .set_permissions(meta.permissions())
            .map_err(ConfigError::Io)?;
    }
    writeln!(temp, "{settings:#}").map_err(ConfigError::Io)?;
    temp.as_file().sync_all().map_err(ConfigError::Io)?;
    if before != read()? {
        return Err(invalid(
            "Claude settings changed. Retry after saving your edits.",
        ));
    }
    if before.is_none() {
        temp.persist_noclobber(file)
    } else {
        temp.persist(file)
    }
    .map_err(|e| ConfigError::Io(e.error))?;
    Ok(if op == "enable-usage" {
        "Enabled. Use Claude Code in the terminal and check Subscriptions after a response."
    } else {
        "Disabled. Existing readings retained."
    }
    .into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edited_commands_and_unreadable_settings_are_preserved()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let cmd = "tokonomi claude-statusline";
        let path = dir.path().join("settings.json");
        assert!(update(dir.path(), "status", cmd, false).is_err());
        for suffix in [
            " --other \"file\"",
            " --config \"file\"extra",
            " --config \"x\" \"y\"",
            " --forward",
            " | cat",
        ] {
            let original =
                json!({"statusLine":{"type":"command","command":format!("{cmd}{suffix}")}})
                    .to_string();
            std::fs::write(&path, &original)?;
            assert!(update(&path, "disable-usage", cmd, false).is_err());
            assert_eq!(std::fs::read_to_string(&path)?, original);
        }
        for current in ["", cmd, "-flag"] {
            std::fs::write(
                &path,
                json!({"statusLine":{"type":"command","command":current}}).to_string(),
            )?;
            assert!(
                update(
                    &path,
                    "enable-usage",
                    "tokonomi claude-statusline --forward",
                    true
                )
                .is_err()
            );
        }
        Ok(())
    }

    // Run the public command paths with private settings and a fake Claude executable.
    // A child process keeps HOME, PATH and stdin local to this test, even under nextest.
    #[cfg(all(unix, feature = "hub"))]
    #[test]
    fn isolated_plan_commands() -> Result<(), Box<dyn std::error::Error>> {
        use std::{
            fs,
            os::unix::fs::PermissionsExt,
            process::{Command, Stdio},
        };
        if std::env::var_os("TOKONOMI_PLAN_TEST_CHILD").is_none() {
            let root = tempfile::tempdir()?;
            for mode in ["subscription", "api", "logged-out", "key", "forward"] {
                let home = tempfile::tempdir_in(root.path())?;
                let mut child = Command::new(std::env::current_exe()?);
                child
                    .args([
                        "--exact",
                        "commands::plans::tests::isolated_plan_commands",
                        "--nocapture",
                    ])
                    .current_dir(home.path())
                    .env_clear()
                    .env("HOME", home.path())
                    .env("PATH", home.path())
                    .env("CLAUDE_CONFIG_DIR", home.path().join("settings"))
                    .env("TOKONOMI_PLAN_TEST_CHILD", mode)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());
                if mode == "key" {
                    child.env("ANTHROPIC_API_KEY", "fixture");
                }
                let mut child = child.spawn()?;
                let input =
                    br#"{"rate_limits":{"five_hour":{"used_percentage":42.25,"resets_at":1800}}}"#;
                child.stdin.take().ok_or("stdin")?.write_all(input)?;
                let out = child.wait_with_output()?;
                let stdout = String::from_utf8(out.stdout)?;
                assert!(
                    out.status.success(),
                    "{mode}: {stdout} {}",
                    String::from_utf8_lossy(&out.stderr)
                );
                assert!(stdout.contains("passed plan fixture"));
                assert_eq!(stdout.contains("used_percentage"), mode == "forward");
            }
            return Ok(());
        }
        let mode = std::env::var("TOKONOMI_PLAN_TEST_CHILD")?;
        let root = std::env::current_dir()?;
        assert_eq!(home_dir(), Some(root.clone()));
        assert_eq!(claude_dir(), Some(root.join("settings")));
        assert_eq!(fs::read_dir(&root)?.count(), 0);
        let cfg = default_config_path();
        let db = root.join("db.sqlite");
        let file = root.join("settings/settings.json");
        fs::create_dir_all(cfg.parent().ok_or("cfg")?)?;
        let config = |enabled: bool| {
            fs::write(
                &cfg,
                json!({"db_path":db,"sources":{"claude_code":{"enabled":enabled}}}).to_string(),
            )
        };
        config(true)?;
        let now = jiff::Timestamp::from_second(1000)?;
        let invoke = |words: &str| {
            run(
                &words
                    .split_whitespace()
                    .map(String::from)
                    .collect::<Vec<_>>(),
                now,
            )
        };
        let fake = root.join("claude");
        let reset = jiff::Timestamp::now().as_second() + 300;
        let event = json!({"type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{"five_hour":{"utilization":0.38,"resetsAt":reset}}}});
        let auth = json!({"loggedIn":mode!="logged-out","authMethod":if mode=="api"{"api_key"}else{"claude.ai"}});
        fs::write(
            &fake,
            format!(
                r#"#!/bin/sh
if [ "$3" = auth ]; then
  echo '{auth}'
  exit 0
fi
[ "$1" = --print ] || exit 2
echo '{event}'
"#
            ),
        )?;
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o700))?;
        match mode.as_str() {
            "forward" => {
                assert_eq!(
                    crate::commands::statusline::record(&["--forward".into()], now)?,
                    ""
                );
                assert_eq!(TokonomiStore::open(&db)?.status_line()?, Some((1000, true)));
            }
            "subscription" => {
                assert_eq!(invoke("claude refresh")?, "5h 38.00%");
                assert_eq!(
                    TokonomiStore::open(&db)?.plan_usage(reset)?[0].0.used_bps,
                    3800
                );
                assert_eq!(crate::commands::statusline::record(&[], now)?, "5h 42.25%");
                assert_eq!(local_setup(false), "manual");
                fs::create_dir_all("settings")?;
                assert_eq!(local_setup(false), "available");
                assert!(!file.exists());
                assert_eq!(local_setup(true), "configured");
                assert!(file.exists());
                assert_eq!(local_setup(false), "configured");
                assert_eq!(invoke("claude status")?, "Tokonomi status line configured");
                assert!(invoke("claude disable-usage")?.starts_with("Disabled."));
                assert!(invoke("claude enable-usage")?.starts_with("Enabled."));
                invoke("claude disable-usage")?;
                fs::write(&file, r#"{"disableAllHooks":true}"#)?;
                assert_eq!(local_setup(false), "disabled");
                fs::write(
                    &file,
                    r#"{"statusLine":{"type":"command","command":"cat"}}"#,
                )?;
                assert_eq!(local_setup(true), "existing");
                assert!(invoke("claude enable-usage --chain")?.starts_with("Enabled."));
                assert!(fs::read_to_string(&file)?.contains("--forward | cat"));
                invoke("claude disable-usage")?;
                assert!(invoke("profile codex 99 --sync")?.contains("sync requested"));
                assert!(invoke("profile claude_code 0")?.contains("sync off"));
                for bad in [
                    "profile codex 100",
                    "profile codex 0 --sync",
                    "profile codex 5 --other",
                    "profile antigravity 3",
                    "claude status --chain",
                    "claude status --config missing",
                    "claude status --other",
                    "other status",
                    "claude enable-usage --other",
                    "unknown codex 2",
                ] {
                    assert!(invoke(bad).is_err(), "{bad}");
                }
                config(false)?;
                assert!(invoke("claude refresh").is_err());
                assert!(invoke("claude enable-usage").is_err());
                assert!(invoke("claude status --config db.sqlite").is_err());
                fs::write("other.json", "{}")?;
                assert!(invoke("profile codex 1 --config other.json")?.contains("profile 1"));
                fs::write(&file, "{}")?;
                assert!(invoke("claude enable-usage --config other.json")?.starts_with("Enabled."));
                assert!(fs::read_to_string(&file)?.contains("other.json"));
                invoke("claude disable-usage")?;
            }
            _ => assert!(invoke("claude refresh").is_err()),
        }
        println!("passed plan fixture");
        Ok(())
    }

    #[test]
    fn setup_never_replaces_an_existing_line_without_opt_in()
    -> Result<(), Box<dyn std::error::Error>> {
        let home = tempfile::tempdir()?;
        let path = home.path().join("settings.json");
        let original = r#"{"model":"sonnet","statusLine":{"type":"command","command":"node ~/.claude/line.js","padding":2}}"#;
        std::fs::write(&path, original)?;
        let cmd = "tokonomi claude-statusline";
        let chain = "tokonomi claude-statusline --forward";
        assert!(update(&path, "enable-usage", cmd, false).is_err());
        update(&path, "disable-usage", cmd, false)?;
        assert_eq!(std::fs::read_to_string(&path)?, original);
        update(&path, "enable-usage", chain, true)?;
        let installed = std::fs::read_to_string(&path)?;
        update(&path, "enable-usage", chain, true)?;
        assert_eq!(installed, std::fs::read_to_string(&path)?);
        assert!(installed.contains("node ~/.claude/line.js"));
        update(&path, "disable-usage", cmd, false)?;
        assert_eq!(
            serde_json::from_str::<Value>(&std::fs::read_to_string(&path)?)?,
            serde_json::from_str::<Value>(original)?
        );
        for input in [
            r#"{"statusLine":{"type":"command","command":"cat | jq .model"}}"#,
            r#"{"disableAllHooks":true}"#,
            "{",
        ] {
            std::fs::write(&path, input)?;
            assert!(update(&path, "enable-usage", chain, true).is_err());
            assert_eq!(std::fs::read_to_string(&path)?, input);
        }
        Ok(())
    }
}
