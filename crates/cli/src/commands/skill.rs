use std::fs;
use std::io;
use std::path::Path;

use crate::cli::CliError;
use crate::config::home_dir;

const SKILL: &str = include_str!("../skills/tokonomi/SKILL.md");
const TARGETS: [(&str, &str, &str); 3] = [
    ("codex", ".codex", ".agents/skills/tokonomi/SKILL.md"),
    ("claude", ".claude", ".claude/skills/tokonomi/SKILL.md"),
    ("cursor", ".cursor", ".cursor/skills/tokonomi/SKILL.md"),
];

pub(crate) const HELP: &str = "Usage: tokonomi skill install [codex|claude|cursor]...
Install the bundled reporting skill for your user across projects.
Choose tools at the prompt, or pass one or more names without prompting:
  tokonomi skill install codex claude
Existing skills are never overwritten. Restart your coding tool if needed.
";

pub(crate) fn run_skill(args: &[String]) -> Result<String, CliError> {
    let Some((cmd, names)) = args.split_first() else {
        return Ok(HELP.into());
    };
    if cmd != "install" {
        return Err(CliError::Args(HELP.trim_end().into()));
    }
    let home = home_dir().filter(|p| p.is_absolute()).ok_or_else(|| {
        CliError::Args("skill install requires an absolute home directory".into())
    })?;
    let mut input = String::new();
    let names: Vec<&str> = if names.is_empty() {
        eprintln!("Install the Tokonomi skill for:");
        for (name, dir, _) in TARGETS {
            let hint = if home.join(dir).is_dir() {
                " (detected)"
            } else {
                ""
            };
            eprintln!("  {name}{hint}");
        }
        eprint!("Enter names separated by spaces, or press Enter to cancel: ");
        io::stdin()
            .read_line(&mut input)
            .map_err(|e| CliError::Args(format!("reading selection: {e}")))?;
        input.split_whitespace().collect()
    } else {
        names.iter().map(String::as_str).collect()
    };
    if names.is_empty() {
        return Ok("Cancelled.".into());
    }

    let mut paths = Vec::new();
    for name in names {
        let (_, _, file) = TARGETS
            .iter()
            .find(|(id, _, _)| *id == name)
            .ok_or_else(|| {
                CliError::Args(format!(
                    "unknown tool '{name}', choose codex, claude or cursor"
                ))
            })?;
        let path = home.join(file);
        if !paths.contains(&path) {
            paths.push(path);
        }
    }

    let mut output = String::new();
    for path in paths {
        let status = install(&path)
            .map_err(|e| CliError::Args(format!("{output}{}: {e}", path.display())))?;
        output.push_str(&format!("{}: {status}\n", path.display()));
    }
    Ok(output)
}

fn install(path: &Path) -> io::Result<&'static str> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let contents = SKILL.replace("\r\n", "\n");
    if tokonomi_core::fs::create_no_clobber(path, contents.as_bytes())? {
        return Ok("installed");
    }
    if fs::symlink_metadata(path)?.is_file() && fs::read(path)? == contents.as_bytes() {
        return Ok("already installed");
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "existing skill differs, move it aside before reinstalling",
    ))
}
