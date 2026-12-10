#![cfg(feature = "hub")]

use std::error::Error;

use tempfile::TempDir;
use tokonomi_cli::cli::run_cli;

type TestResult = Result<(), Box<dyn Error>>;

// Covers: R-LFT-22
#[test]
fn dashboard_command_is_listed_in_help_and_serves_unified_defaults() -> TestResult {
    let help = run_cli(["tokonomi", "--help"])?;
    assert!(
        help.contains("dashboard"),
        "`tokonomi --help` should document `dashboard`: {help}"
    );

    // Passing an invalid config file to `tokonomi dashboard --config ...` must route into
    // the exact same Hub serve startup validation path and reject it with an error naming the path.
    let dir = TempDir::new()?;
    let bad_cfg = dir.path().join("config.json");
    let db = dir.path().join("tokonomi.sqlite");
    std::fs::write(&bad_cfg, r#"{"unknown_dashboard_key": true}"#)?;

    let err = run_cli([
        "tokonomi",
        "dashboard",
        "--db",
        &db.to_string_lossy(),
        "--config",
        &bad_cfg.to_string_lossy(),
    ])
    .err()
    .ok_or("expected dashboard to reject invalid config")?;
    let msg = err.to_string();
    assert!(
        msg.contains("unknown_dashboard_key") || msg.contains("config.json"),
        "unexpected error from `tokonomi dashboard`: {msg}"
    );
    Ok(())
}
