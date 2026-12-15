#![cfg(all(feature = "hub", unix))]

use std::process::{Command, Stdio};

// Covers: R-OWNER-1 R-OWNER-2 R-OWNER-3 R-OWNER-8 R-ACCOUNT-3 R-IDENTITY-4 R-ACCESS-3 R-ACCESS-5
#[test]
fn owner_setup_and_recovery_use_a_private_terminal() -> Result<(), Box<dyn std::error::Error>> {
    let home = tempfile::tempdir()?;
    // Python's standard library can drive a controlling terminal without unsafe Rust.
    let status = Command::new("python3")
        .args(["-I", "-c", include_str!("contracts/owner_terminal.py")])
        .arg(env!("CARGO_BIN_EXE_tokonomi"))
        .env("HOME", home.path())
        .current_dir(home.path())
        .stdin(Stdio::null())
        .status()?;
    assert!(status.success(), "owner terminal scenario failed: {status}");
    Ok(())
}
