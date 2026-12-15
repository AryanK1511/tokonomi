use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tempfile::TempDir;

type Test = Result<(), Box<dyn std::error::Error>>;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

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

// Covers: R-REL-12, R-REL-13, R-REL-16, R-REL-22, R-REL-25, R-REL-28
#[test]
fn release_recipes_are_available_without_running_a_nested_build_or_publish() -> Test {
    let justfile = fs::read_to_string(root().join("justfile"))?;
    for recipe in [
        "release-build",
        "release-check",
        "release-rc",
        "release-promote",
        "release-homebrew",
        "release-list",
    ] {
        let line = justfile
            .lines()
            .find(|l| l.split([' ', ':']).next() == Some(recipe))
            .ok_or_else(|| format!("missing just {recipe}"))?;
        let (signature, _) = line.split_once(':').ok_or("missing recipe")?;
        let takes_version = matches!(recipe, "release-promote" | "release-homebrew");
        assert_eq!(
            signature.split_whitespace().count(),
            if takes_version { 2 } else { 1 },
            "{recipe}"
        );
    }
    Ok(())
}

// Covers: R-REL-19, R-REL-24, R-REL-21, R-REL-26, INV-7
#[test]
fn publication_workflows_require_explicit_dispatch_and_cover_the_platform_matrix() -> Test {
    let mut workflows = String::new();
    for file in fs::read_dir(root().join(".github/workflows"))? {
        let path = file?.path();
        if !matches!(
            path.extension().and_then(|s| s.to_str()),
            Some("yaml" | "yml")
        ) {
            continue;
        }
        let text = fs::read_to_string(path)?
            .lines()
            .filter(|s| !s.trim_start().starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n");
        if !text.contains("release") || !text.contains("contents: write") {
            continue;
        }
        assert!(
            text.contains("workflow_dispatch:") || text.contains("workflow_call:"),
            "unexpected publication trigger"
        );
        for forbidden in [
            "push:",
            "schedule:",
            "pull_request:",
            "workflow_run:",
            "gh release delete",
            "--clobber",
            "git push --force",
        ] {
            assert!(!text.contains(forbidden), "{forbidden}");
        }
        workflows.push_str(&text);
    }
    assert!(
        workflows.contains("workflow_dispatch:"),
        "missing manual release workflow"
    );
    for os in ["macos", "linux", "windows"] {
        assert!(workflows.contains(os));
    }
    assert!(workflows.contains("arm64") || workflows.contains("aarch64"));
    assert!(workflows.contains("x64") || workflows.contains("x86_64"));
    Ok(())
}

// Covers: R-REL-29, R-REL-32, R-REL-35, R-REL-37
#[test]
fn both_installers_offer_selection_and_route_existing_installations_to_upgrade() -> Test {
    for (file, channel, version) in [
        ("install.sh", "--channel", "--version"),
        ("install.ps1", "channel", "version"),
    ] {
        let path = root().join(file);
        assert!(path.is_file(), "missing {file}");
        let installer = fs::read_to_string(path)?
            .lines()
            .filter(|s| !s.trim_start().starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n")
            .to_lowercase();
        for required in [channel, version, "upgrade", "sha256sums"] {
            assert!(installer.contains(required), "{file}: {required}");
        }
        for forbidden in [
            "sudo ",
            "-verb runas",
            "agent enroll",
            "agent run",
            "hub serve",
            "install-service",
        ] {
            assert!(!installer.contains(forbidden), "{file}: {forbidden}");
        }
    }
    Ok(())
}
