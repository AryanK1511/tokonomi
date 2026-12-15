#[path = "release/support.rs"]
mod support;

use std::path::Path;
use support::{COMMIT, PLATFORMS, TestSigner, candidate};
use tokonomi_cli::release::{
    Signature, installer_target, package, verify_archive_paths, verify_package,
};
use tokonomi_core::model::sha256_hex;

const RC: &str = "0.2.0-rc.10";

// Covers: R-REL-7, R-REL-8, R-REL-35, INV-8
#[test]
fn each_platform_has_separately_authenticated_metadata_and_unchanged_payload() -> Result<(), String>
{
    let signer = TestSigner("trusted");
    let release = candidate(RC)?;
    let sums = std::str::from_utf8(&release.checksums).map_err(|e| e.to_string())?;
    assert!(signer.verify(&release.checksums, &release.signature));
    assert_eq!(release.packages.len(), 5);
    for platform in PLATFORMS {
        verify_package(&release, RC, platform, &signer)?;
        let pkg = release
            .packages
            .iter()
            .find(|p| p.platform == platform)
            .ok_or(platform)?;
        assert_eq!(pkg.label, RC);
        assert_eq!(pkg.executable, platform.as_bytes());
        let ext = if platform == "windows-x64" {
            "zip"
        } else {
            "tar.gz"
        };
        assert!(sums.contains(&format!("tokonomi-{platform}.{ext}")));
        assert!(sums.contains(RC));
        for bytes in [&pkg.archive, &pkg.executable, &pkg.metadata] {
            assert!(!bytes.is_empty());
            assert!(sums.contains(&sha256_hex(bytes)));
        }
        let json: serde_json::Value =
            serde_json::from_slice(&pkg.metadata).map_err(|e| e.to_string())?;
        let values = json.to_string();
        let (os, arch) = platform.split_once('-').ok_or(platform)?;
        for expected in [RC, COMMIT, os, arch, &sha256_hex(&pkg.executable)] {
            assert!(values.contains(expected), "{expected}: {values}");
        }
    }
    Ok(())
}

// Covers: R-REL-8, R-REL-9, R-REL-35, R-REL-36
#[test]
fn unsigned_wrong_key_wrong_target_and_tampered_assets_are_rejected() -> Result<(), String> {
    let signer = TestSigner("trusted");
    let input = PLATFORMS.map(|p| (p, p.as_bytes()));
    assert!(package(RC, COMMIT, &input, &TestSigner("")).is_err());
    let valid = candidate(RC)?;
    let target = &valid.packages[0].platform;
    verify_package(&valid, RC, target, &signer)?;
    assert!(verify_package(&valid, "0.2.0", target, &signer).is_err());
    assert!(verify_package(&valid, RC, "linux-x86", &signer).is_err());
    assert!(verify_package(&valid, RC, target, &TestSigner("other")).is_err());
    for mutation in 0..9 {
        let mut release = candidate(RC)?;
        match mutation {
            0 => release.signature.clear(),
            1 => release.signature[0] ^= 1,
            2 => release.checksums[0] ^= 1,
            3 => release.packages[0].archive[0] ^= 1,
            4 => release.packages[0].executable[0] ^= 1,
            5 => release.packages[0].metadata.clear(),
            6 => release.packages[0].metadata = release.packages[1].metadata.clone(),
            7 => {
                release.checksums.extend_from_within(..);
                release.signature = signer.sign(&release.checksums)?;
            }
            _ => {
                release.checksums.clear();
                release.signature = signer.sign(&release.checksums)?;
            }
        }
        assert!(
            verify_package(&release, RC, target, &signer).is_err(),
            "mutation {mutation}"
        );
    }
    Ok(())
}

// Covers: R-REL-7, R-REL-36
#[test]
fn archives_require_exactly_two_regular_siblings() -> Result<(), String> {
    for executable in ["tokonomi", "tokonomi.exe"] {
        let binary = (Path::new(executable), false);
        let metadata = (Path::new("release.json"), false);
        verify_archive_paths(&[binary, metadata], executable)?;
        for invalid in [
            vec![binary],
            vec![binary, binary, metadata],
            vec![(binary.0, true), metadata],
            vec![binary, (metadata.0, true)],
        ] {
            assert!(verify_archive_paths(&invalid, executable).is_err());
        }
        for extra in [
            "../escape",
            "/etc/passwd",
            r"..\escape",
            "other",
            "nested/tokonomi",
        ] {
            assert!(
                verify_archive_paths(&[metadata, binary, (Path::new(extra), false)], executable)
                    .is_err()
            );
        }
    }
    Ok(())
}

// Covers: R-REL-29, R-REL-30, R-REL-1, R-REL-5
#[test]
fn installer_selectors_and_destinations_are_platform_specific() -> Result<(), String> {
    let home = Path::new("home");
    let local = Path::new("appdata");
    for platform in PLATFORMS {
        let windows = platform == "windows-x64";
        let (channel, version, dest) = if windows {
            (
                "-Channel",
                "-Version",
                local.join("Tokonomi/bin/tokonomi.exe"),
            )
        } else {
            ("--channel", "--version", home.join(".local/bin/tokonomi"))
        };
        let target = |args: &[&str]| installer_target(args, platform, home, local);
        for (args, expected) in [
            (vec![channel, "rc"], "rc"),
            (vec![], "stable"),
            (vec![version, RC], RC),
            (vec![channel, "stable"], "stable"),
        ] {
            assert_eq!(target(&args)?, (dest.clone(), expected.into()));
        }
        for args in [
            vec![version, RC, channel, "rc"],
            vec![version, "stable"],
            vec![channel, RC],
            vec![channel, "beta"],
            vec![channel, "rc", channel, "stable"],
            vec![version],
            vec!["--prefix", "elsewhere"],
            vec!["-InstallDir", "elsewhere"],
        ] {
            assert!(target(&args).is_err(), "{args:?}");
        }
    }
    assert!(installer_target(&[], "windows-arm64", home, local).is_err());
    Ok(())
}

// Covers: R-REL-7, INV-8
#[test]
fn independent_archive_reader_recovers_both_files_byte_for_byte()
-> Result<(), Box<dyn std::error::Error>> {
    let release = candidate(RC)?;
    let scratch = tempfile::TempDir::new()?;
    // Read archive members without extracting paths or running packaged code.
    let script = r#"
import pathlib, sys, tarfile, zipfile
path, exe = sys.argv[1:]
if exe.endswith('.exe'):
    with zipfile.ZipFile(path) as archive:
        assert sorted(archive.namelist()) == sorted([exe,'release.json'])
        binary, metadata = archive.read(exe), archive.read('release.json')
else:
    with tarfile.open(path,'r:gz') as archive:
        assert sorted(archive.getnames()) == sorted([exe,'release.json'])
        assert all(member.isfile() for member in archive)
        assert archive.getmember(exe).mode & 0o111
        binary = archive.extractfile(exe).read()
        metadata = archive.extractfile('release.json').read()
assert binary == pathlib.Path('executable').read_bytes()
assert metadata == pathlib.Path('metadata').read_bytes()
"#;
    for pkg in release.packages {
        let dir = scratch.path();
        std::fs::write(dir.join("archive"), pkg.archive)?;
        std::fs::write(dir.join("executable"), pkg.executable)?;
        std::fs::write(dir.join("metadata"), pkg.metadata)?;
        let exe = if pkg.platform == "windows-x64" {
            "tokonomi.exe"
        } else {
            "tokonomi"
        };
        let output = std::process::Command::new(if cfg!(windows) { "python" } else { "python3" })
            .current_dir(dir)
            .args(["-I", "-c", script, "archive", exe])
            .output()?;
        assert!(
            output.status.success(),
            "{}: {}",
            pkg.platform,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}
