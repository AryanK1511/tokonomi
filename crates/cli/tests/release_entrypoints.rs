use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use tempfile::TempDir;

type Test = Result<(), Box<dyn std::error::Error>>;

fn isolated(home: &Path, bin: &Path) -> Command {
    let mut cmd = Command::new(bin);
    cmd.current_dir(home)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("XDG_CACHE_HOME", home.join(".cache"))
        .env("LOCALAPPDATA", home.join("appdata"))
        .env("PATH", home.join("empty"))
        .stdin(Stdio::null());
    cmd
}

// Covers: R-REL-10, R-REL-5, R-INIT-8
#[test]
fn standalone_version_ignores_unmatched_metadata_and_needs_no_configuration() -> Test {
    let home = TempDir::new()?;
    let root = home.path();
    let bin = root.join(format!("tokonomi{}", std::env::consts::EXE_SUFFIX));
    fs::copy(env!("CARGO_BIN_EXE_tokonomi"), &bin)?;
    for forged in [false, true] {
        if forged {
            fs::write(
                root.join("release.json"),
                br#"{"label":"9.0.0-rc.4","commit":"bad","sha256":"bad"}"#,
            )?;
        }
        let output = isolated(root, &bin).arg("--version").output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let message = std::str::from_utf8(&output.stdout)?.trim();
        let prefix = format!("tokonomi {} (", env!("CARGO_PKG_VERSION"));
        let commit = message
            .strip_prefix(&prefix)
            .and_then(|s| s.strip_suffix(')'))
            .ok_or(message.to_string())?;
        assert!(commit.len() >= 7 && commit.bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(!root.join(".config/tokonomi").exists());
    }
    Ok(())
}

// Covers: R-REL-11
#[test]
fn help_exposes_the_release_commands_and_keeps_the_runtime_commands() -> Test {
    let home = TempDir::new()?;
    for option in ["--help", "-h", "help"] {
        let output = isolated(home.path(), Path::new(env!("CARGO_BIN_EXE_tokonomi")))
            .arg(option)
            .output()?;
        let help = std::str::from_utf8(&output.stdout)?;
        assert!(output.status.success());
        for word in [
            "local",
            "agent",
            "hub",
            "pricing",
            "--version",
            "upgrade",
            "stable",
            "rc",
            "uninstall",
            "--purge",
        ] {
            assert!(help.contains(word), "missing {word}: {help}");
        }
    }
    Ok(())
}

// Covers: R-INIT-8, R-REL-39, R-REL-52
#[test]
fn bare_cli_refuses_unmanaged_update_and_noninteractive_purge_without_creating_config() -> Test {
    let home = TempDir::new()?;
    let root = home.path();
    let bin = root.join(format!("tokonomi{}", std::env::consts::EXE_SUFFIX));
    fs::copy(env!("CARGO_BIN_EXE_tokonomi"), &bin)?;
    let marker = root.join(".local/share/tokonomi/tokonomi.sqlite");
    fs::create_dir_all(marker.parent().ok_or("missing parent")?)?;
    fs::write(&marker, "keep")?;
    for args in [&["upgrade"][..], &["uninstall", "--purge"]] {
        let output = isolated(root, &bin).args(args).output()?;
        let err = String::from_utf8_lossy(&output.stderr);
        assert!(!err.contains("unknown subcommand"), "{err}");
        if args[0] == "upgrade" {
            assert!(!output.status.success());
            assert!(err.contains("install") || err.contains("archive"));
        }
        assert!(!root.join(".config/tokonomi/config.json").exists());
        assert_eq!(fs::read(&marker)?, b"keep");
        assert!(bin.exists());
    }
    Ok(())
}
