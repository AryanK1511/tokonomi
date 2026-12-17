use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn cli(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_tokonomi"));
    cmd.current_dir(home)
        .env("HOME", home)
        .env_remove("USERPROFILE");
    cmd
}

// Covers: R-SKILL-1
#[test]
fn discover_skill_and_stored_reports_without_setup() -> TestResult {
    let home = TempDir::new()?;
    for (args, terms) in [
        (vec!["--help"], vec!["skill install"]),
        (
            vec!["skill", "--help"],
            vec!["skill install codex", "claude", "cursor"],
        ),
        (
            vec!["local", "--help"],
            vec![
                "--no-scan --json",
                "UTC",
                "total_token_count",
                "actual_spend_usd",
                "total_cost_usd",
            ],
        ),
    ] {
        let out = cli(home.path()).args(args).output()?;
        assert!(out.status.success());
        let help = String::from_utf8(out.stdout)?;
        for term in terms {
            assert!(help.contains(term), "missing {term} in {help}");
        }
    }
    assert!(home.path().read_dir()?.next().is_none());
    Ok(())
}

// Covers: R-SKILL-2, R-SKILL-3
#[test]
fn choose_tools_or_cancel_without_touching_projects() -> TestResult {
    let dir = TempDir::new()?;
    let home = dir.path();
    fs::create_dir(home.join(".codex"))?;
    for answer in ["", "\n", "codex claude\n"] {
        let mut child = cli(home)
            .args(["skill", "install"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .ok_or("no stdin")?
            .write_all(answer.as_bytes())?;
        let out = child.wait_with_output()?;
        assert!(out.status.success());
        let prompt = String::from_utf8(out.stderr)?;
        assert!(
            prompt
                .lines()
                .any(|line| line.contains("codex") && line.contains("detected"))
        );
        assert!(prompt.contains("claude") && prompt.contains("cursor"));
        if answer.trim().is_empty() {
            assert_eq!(home.read_dir()?.count(), 1);
        }
    }
    let skill = fs::read_to_string(home.join(".agents/skills/tokonomi/SKILL.md"))?;
    assert!(skill.starts_with("---\nname: tokonomi\n") && skill.contains("tokonomi local --help"));
    assert_eq!(
        skill,
        fs::read_to_string(home.join(".claude/skills/tokonomi/SKILL.md"))?
    );
    assert!(!home.join(".cursor").exists());
    assert!(!home.join("AGENTS.md").exists());
    assert!(!home.join(".config").exists());
    Ok(())
}

// Covers: R-SKILL-3, R-SKILL-4
#[test]
fn validate_before_writing_and_preserve_existing_files() -> TestResult {
    let dir = TempDir::new()?;
    let home = dir.path();
    let install = |names: &[&str]| cli(home).args(["skill", "install"]).args(names).output();
    assert!(!install(&["cursor", "unknown"])?.status.success());
    assert!(home.read_dir()?.next().is_none());
    let out = install(&["cursor", "codex"])?;
    assert!(out.status.success() && out.stderr.is_empty());
    let path = home.join(".cursor/skills/tokonomi/SKILL.md");
    assert_eq!(
        fs::read(&path)?,
        fs::read(home.join(".agents/skills/tokonomi/SKILL.md"))?
    );
    let again = install(&["cursor"])?;
    assert!(again.status.success());
    assert!(String::from_utf8(again.stdout)?.contains("already installed"));
    fs::write(&path, "custom")?;
    let conflict = install(&["cursor"])?;
    assert!(!conflict.status.success());
    assert!(String::from_utf8(conflict.stderr)?.contains(&path.display().to_string()));
    assert_eq!(fs::read_to_string(path)?, "custom");
    fs::write(home.join(".claude"), "blocked")?;
    assert!(!install(&["claude"])?.status.success());
    let missing = cli(home)
        .env_remove("HOME")
        .args(["skill", "install", "claude"])
        .output()?;
    assert!(!missing.status.success() && !missing.stderr.is_empty());
    Ok(())
}
