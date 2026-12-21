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
        if !matches!(tool, Tool::ClaudeCode | Tool::Codex)
            || slot > 99
            || (!opts.is_empty() && !sync)
            || (sync && slot == 0)
        {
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
        Ok("available") if update(&path, "enable-usage", cmd, false).is_ok() => "configured",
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
        "Enabled. Use Claude Code in the terminal and check Overview after a response."
    } else {
        "Disabled. Existing readings retained."
    }
    .into())
}

#[cfg(test)]
mod tests {
    use super::*;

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
