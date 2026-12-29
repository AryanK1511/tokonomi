#![cfg(unix)]

use std::path::Path;
use std::process::Command;

// Run the Python companion contracts in Linux CI as well as on macOS.
fn check(suite: &str) -> Result<(), Box<dyn std::error::Error>> {
    let home = tempfile::tempdir()?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let status = Command::new("python3")
        .args(["-I", "-B"])
        .arg(root.join("tests/contracts/companion.py"))
        .arg(suite)
        .current_dir(root.join("../../macos"))
        .env("HOME", home.path())
        .status()?;
    assert!(status.success(), "{suite} failed: {status}");
    Ok(())
}

// Covers: R-MAC-1 R-MAC-2 R-MAC-8 R-MAC-9
#[test]
fn companion_installation_and_permissions() -> Result<(), Box<dyn std::error::Error>> {
    check("Installation")
}

// Covers: R-MAC-3 R-MAC-4 R-MAC-5 R-MAC-6 R-MAC-7 R-MAC-9 R-MAC-10 R-MAC-11 R-MAC-12
#[test]
fn companion_usage_and_collection() -> Result<(), Box<dyn std::error::Error>> {
    check("Usage")
}
