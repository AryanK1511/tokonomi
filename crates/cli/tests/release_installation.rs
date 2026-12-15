use Operation::*;
use std::fs;
use std::path::Path;
use tempfile::TempDir;
use tokonomi_cli::release::installation::{
    Installation, Operation, Owner, Service, install, uninstall, upgrade,
};
use tokonomi_core::model::sha256_hex;

type Test = Result<(), Box<dyn std::error::Error>>;

fn original(path: &Path) -> Installation<'_> {
    Installation {
        executable: path,
        owner: Owner::Installer,
        label: Some("0.2.0-rc.4"),
        services: &[],
        foreground: false,
    }
}

fn services(path: &Path) -> [Service<'_>; 4] {
    [
        Service {
            name: "hub",
            executable: path,
            args: &["hub", "serve", "--no-scan"],
            running: true,
        },
        Service {
            name: "agent",
            executable: path,
            args: &["agent", "run", "--config", "custom.json"],
            running: true,
        },
        Service {
            name: "idle",
            executable: path,
            args: &[],
            running: false,
        },
        Service {
            name: "foreign",
            executable: Path::new("other/tokonomi"),
            args: &[],
            running: true,
        },
    ]
}

// Covers: R-REL-31, R-REL-34, R-REL-37
#[test]
fn conflict_or_failed_stage_leaves_no_second_installation_or_profile_edit() -> Test {
    let home = TempDir::new()?;
    let profile = home.path().join(".profile");
    let bin = home.path().join(".local/bin/tokonomi");
    let other = home.path().join("brew/tokonomi");
    fs::create_dir_all(other.parent().ok_or("parent")?)?;
    fs::write(&other, "homebrew")?;
    fs::write(&profile, "export USER_SETTING=yes\n")?;
    let conflict = install(&bin, Some(&other), &profile, &mut |_| Ok(()));
    assert!(conflict.is_err_and(|e| e.contains(&other.display().to_string())));
    assert!(!bin.exists());
    let mut staged = false;
    let failed = install(&bin, None, &profile, &mut |path| {
        staged = true;
        fs::write(path, "partial").map_err(|e| e.to_string())?;
        Err("failed download".into())
    });
    assert!(staged && failed.is_err());
    assert!(!bin.exists());
    assert_eq!(fs::read_to_string(&other)?, "homebrew");
    assert_eq!(fs::read_to_string(&profile)?, "export USER_SETTING=yes\n");
    assert!(!home.path().join(".local/share/tokonomi").exists());
    assert!(!home.path().join(".config/tokonomi").exists());
    Ok(())
}

// Covers: R-REL-33, R-REL-37, R-REL-30
#[test]
fn profile_edits_preserve_existing_entries_and_do_not_duplicate_the_bin_directory() -> Test {
    for present in [true, false] {
        let home = TempDir::new()?;
        let profile = home.path().join(".profile");
        let dir = home.path().join(".local/bin");
        let bin = dir.join("tokonomi");
        let existing = if present {
            format!("export PATH=\"{}:$PATH\"\n", dir.display())
        } else {
            String::new()
        };
        let before = format!("export USER_SETTING=yes\n{existing}");
        fs::write(&profile, &before)?;
        let message = install(&bin, None, &profile, &mut |path| {
            fs::write(path, "verified").map_err(|e| e.to_string())
        })?;
        assert_eq!(fs::read(&bin)?, b"verified");
        let after = fs::read_to_string(&profile)?;
        assert!(after.contains(&before));
        if present {
            assert_eq!(after, before);
        } else {
            assert!(after.contains("PATH") && (after.contains(".local/bin")));
            assert!(message.contains("PATH") || message.contains("source"));
        }
        assert!(!home.path().join(".local/share/tokonomi").exists());
    }
    Ok(())
}

// Covers: R-REL-38, R-REL-39, R-REL-40, R-REL-41, R-REL-42
#[test]
fn upgrades_observe_ownership_downgrade_and_exact_promoted_bytes() -> Test {
    let dir = TempDir::new()?;
    let bin = dir.path().join("tokonomi");
    fs::write(&bin, "old")?;
    let mut app = original(&bin);
    let mut calls = vec![];
    let same = sha256_hex(b"old");
    let other = sha256_hex(b"new");
    let mut record = |op| {
        calls.push(op);
        Ok(())
    };
    app.owner = Owner::Homebrew;
    assert!(
        upgrade(&app, "0.2.0", false, &other, &mut record)
            .is_err_and(|e| e.contains("brew upgrade tokonomi"))
    );
    app.owner = Owner::Manual;
    app.label = None;
    assert!(upgrade(&app, "0.2.0", false, &other, &mut record).is_err());
    app.label = Some("0.2.0-rc.4");
    assert!(
        upgrade(&app, "0.1.0", false, &other, &mut record)
            .is_err_and(|e| e.contains("0.2.0-rc.4") && e.contains("0.1.0"))
    );
    upgrade(&app, "0.2.0-rc.4", false, &same, &mut record)?;
    let message = upgrade(&app, "0.2.0", false, &same, &mut record)?;
    assert!(message.contains("0.2.0-rc.4") && message.contains("0.2.0 "));
    assert_eq!(calls, [ReplaceMetadata]);
    calls.clear();
    let warning = upgrade(&app, "0.1.0", true, &other, &mut |op| {
        calls.push(op);
        Ok(())
    })?;
    assert!(warning.to_lowercase().contains("database"));
    assert!(calls.contains(&Replace));
    Ok(())
}

// Covers: R-REL-42, R-REL-43, R-REL-44, R-REL-45, R-REL-36
#[test]
fn different_candidate_stages_before_stopping_and_restarts_only_running_owned_services() -> Test {
    let home = TempDir::new()?;
    let bin = home.path().join("tokonomi");
    fs::write(&bin, "other candidate")?;
    let services = services(&bin);
    let app = Installation {
        services: &services,
        foreground: true,
        ..original(&bin)
    };
    let mut ops = vec![];
    let result = upgrade(&app, "0.2.0", false, &sha256_hex(b"selected"), &mut |op| {
        ops.push(op);
        Ok(())
    })?;
    assert!(result.to_lowercase().contains("restart"));
    assert_eq!(ops.first(), Some(&Stage));
    assert_eq!(ops.last(), Some(&Commit));
    let split = ops
        .iter()
        .position(|x| *x == Replace)
        .ok_or("no replacement")?;
    assert_eq!(split, 3);
    for service in &services[..2] {
        assert!(ops[..split].contains(&Stop(service.name.into())));
        let start = Start(
            service.name.into(),
            service.args.iter().map(|s| s.to_string()).collect(),
        );
        let mut after = ops[split..].iter();
        assert!(after.any(|op| *op == start));
        assert!(after.any(|op| *op == CheckProcess(service.name.into(), 30)));
    }
    assert!(ops.contains(&CheckHub(30)));
    assert_eq!(ops.iter().filter(|op| matches!(op, Start(..))).count(), 2);
    Ok(())
}

// Covers: R-REL-36, R-REL-43, R-REL-44, R-REL-45, R-REL-46, R-REL-47
#[test]
fn failed_stage_or_restart_preserves_data_and_reports_recovery() -> Test {
    for failure in [Stage, Replace, CheckProcess("hub".into(), 30), CheckHub(30)] {
        let home = TempDir::new()?;
        let bin = home.path().join("tokonomi");
        fs::write(&bin, "old")?;
        seed(home.path())?;
        let services = services(&bin);
        let app = Installation {
            services: &services[..1],
            ..original(&bin)
        };
        let mut ops = vec![];
        let mut failed = false;
        let outcome = upgrade(&app, "0.3.0", false, &sha256_hex(b"new"), &mut |op| {
            ops.push(op);
            if !failed && ops.last() == Some(&failure) {
                failed = true;
                return Err("injected fault".into());
            }
            Ok(())
        });
        assert!(failed && outcome.is_err_and(|e| e.contains("injected fault")));
        if failure == Stage {
            assert_eq!(ops, [Stage]);
        } else {
            let restored = ops
                .iter()
                .position(|op| *op == Restore)
                .ok_or("missing restore")?;
            assert!(
                ops[restored + 1..]
                    .iter()
                    .any(|op| matches!(op,Start(s,_) if s=="hub"))
            );
        }
        assert!(!ops.contains(&Commit));
        preserved(home.path())?;
    }
    Ok(())
}

const DATA: [&str; 8] = [
    ".local/share/tokonomi/tokonomi.sqlite",
    ".local/share/tokonomi/tokonomi.sqlite-wal",
    ".local/share/tokonomi/tokonomi.sqlite-shm",
    ".local/share/tokonomi/traces/chunk.zst",
    ".config/tokonomi/config.json",
    ".config/tokonomi/credentials.json",
    ".cache/tokonomi/pricing/rates",
    "xdg/tokonomi/pricing/rates",
];
const KEEP: [&str; 4] = [
    "custom/custom.sqlite",
    "custom/traces/chunk.zst",
    ".claude/projects/tool.jsonl",
    ".local/share/tokonomi/notes.txt",
];

fn seed(home: &Path) -> Test {
    for name in DATA.into_iter().chain(KEEP) {
        let path = home.join(name);
        fs::create_dir_all(path.parent().ok_or("parent")?)?;
        fs::write(path, name)?;
    }
    fs::write(
        home.join(DATA[4]),
        serde_json::json!({"db_path":home.join(KEEP[0])}).to_string(),
    )?;
    Ok(())
}

fn preserved(home: &Path) -> Test {
    for name in DATA.into_iter().chain(KEEP) {
        let expected = if name == DATA[4] {
            serde_json::json!({"db_path":home.join(KEEP[0])}).to_string()
        } else {
            name.into()
        };
        assert_eq!(fs::read_to_string(home.join(name))?, expected);
    }
    Ok(())
}

// Covers: R-REL-48, R-REL-49, R-REL-50, R-REL-51
#[test]
fn uninstall_respects_package_ownership_and_preserves_state() -> Test {
    for owner in [Owner::Installer, Owner::Homebrew, Owner::Manual] {
        let home = TempDir::new()?;
        let root = home.path();
        seed(root)?;
        let bin = root.join("bin/tokonomi");
        let services = services(&bin);
        let mut ops = vec![];
        let app = Installation {
            owner,
            services: &services,
            ..original(&bin)
        };
        let message = uninstall(&app, root, None, false, &mut |_| None, &mut |op| {
            ops.push(op);
            Ok(())
        })?;
        for s in &services[..3] {
            assert_eq!(ops.contains(&Stop(s.name.into())), s.running);
            assert!(ops.contains(&Unregister(s.name.into())));
        }
        assert!(
            !ops.contains(&Stop("foreign".into())) && !ops.contains(&Unregister("foreign".into()))
        );
        assert_eq!(
            ops.contains(&RemovePackage),
            matches!(owner, Owner::Installer)
        );
        assert_eq!(
            ops.contains(&RemovePathEntry),
            matches!(owner, Owner::Installer)
        );
        match owner {
            Owner::Homebrew => assert!(message.contains("brew uninstall tokonomi")),
            Owner::Manual => assert!(
                message.contains("release.json") && message.contains(&bin.display().to_string())
            ),
            _ => {}
        }
        preserved(root)?;
    }
    Ok(())
}

// Covers: R-REL-52, R-REL-54
#[test]
fn purge_requires_confirmation_before_any_change_and_stops_on_busy_data() -> Test {
    for answer in [None, Some(false), Some(true)] {
        let home = TempDir::new()?;
        let root = home.path();
        seed(root)?;
        let bin = root.join("tokonomi");
        let services = services(&bin);
        let app = Installation {
            services: &services[..1],
            ..original(&bin)
        };
        let mut preview = String::new();
        let mut ops = vec![];
        let result = uninstall(
            &app,
            root,
            Some(&root.join("xdg")),
            true,
            &mut |text| {
                preview = text.into();
                answer
            },
            &mut |op| {
                ops.push(op);
                Err("service is busy".into())
            },
        );
        for name in [DATA[0], DATA[4], DATA[5], KEEP[0]] {
            assert!(
                preview.contains(&root.join(name).display().to_string()),
                "{preview}"
            );
        }
        if answer == Some(true) {
            assert!(result.is_err());
            assert_eq!(ops, [Stop("hub".into())]);
        } else {
            assert!(ops.is_empty());
        }
        preserved(root)?;
    }
    Ok(())
}

// Covers: R-REL-50, R-REL-52, R-REL-53, R-REL-55
#[test]
fn explicit_purge_is_bounded_to_known_local_files() -> Test {
    let home = TempDir::new()?;
    let root = home.path();
    seed(root)?;
    let bin = root.join("brew/tokonomi");
    let app = Installation {
        owner: Owner::Homebrew,
        ..original(&bin)
    };
    let message = uninstall(
        &app,
        root,
        Some(&root.join("xdg")),
        true,
        &mut |_| Some(true),
        &mut |op| {
            assert!(!matches!(op, RemovePackage | RemovePathEntry));
            Ok(())
        },
    )?;
    assert!(message.contains("brew uninstall tokonomi"));
    for name in DATA {
        assert!(!root.join(name).exists(), "{name}");
    }
    for name in KEEP {
        assert_eq!(fs::read_to_string(root.join(name))?, name);
    }
    Ok(())
}

// Covers: R-REL-55, R-REL-53
#[cfg(unix)]
#[test]
fn purge_does_not_traverse_redirected_config_root() -> Test {
    let home = TempDir::new()?;
    let other = TempDir::new()?;
    seed(other.path())?;
    let root = home.path();
    std::os::unix::fs::symlink(other.path().join(".config"), root.join(".config"))?;
    let bin = root.join("tokonomi");
    let result = uninstall(
        &original(&bin),
        root,
        None,
        true,
        &mut |_| Some(true),
        &mut |_| Ok(()),
    );
    let message = result.unwrap_or_else(|e| e);
    assert!(message.contains(".config"));
    preserved(other.path())?;
    Ok(())
}
