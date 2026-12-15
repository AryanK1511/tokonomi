use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use tempfile::TempDir;
use tokonomi_cli::config::resolve_hub_db_path;
use tokonomi_integrations::config::parse_tokonomi_config;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const DEAD_PROXY: &str = "http://127.0.0.1:9";

fn tokonomi(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_tokonomi"));
    cmd.env("HOME", home)
        .env_remove("USERPROFILE")
        .env("XDG_CACHE_HOME", home.join(".cache"))
        .env("http_proxy", DEAD_PROXY)
        .env("https_proxy", DEAD_PROXY)
        .env("HTTPS_PROXY", DEAD_PROXY)
        .env("ALL_PROXY", DEAD_PROXY)
        .env("all_proxy", DEAD_PROXY);
    cmd
}

fn run(home: &Path, args: &[&str]) -> Result<Output, Box<dyn std::error::Error>> {
    Ok(tokonomi(home).args(args).stdin(Stdio::null()).output()?)
}

fn config_path(home: &Path) -> PathBuf {
    home.join(".config/tokonomi/config.json")
}

fn created_lines(stderr: &str) -> Vec<&str> {
    stderr
        .lines()
        .filter(|l| l.contains("created config"))
        .collect()
}

fn wait_for_exit(
    child: &mut Child,
    limit: Duration,
) -> Result<Option<std::process::ExitStatus>, Box<dyn std::error::Error>> {
    let start = Instant::now();
    while start.elapsed() < limit {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(None)
}

// Covers: R-INIT-7, R-INIT-11, R-CLI-4
#[test]
fn local_and_agent_create_initial_config_once_and_report_it_on_stderr() -> TestResult {
    for args in [
        vec!["agent", "status"],
        vec!["local", "--no-scan", "--json"],
    ] {
        let home = TempDir::new()?;
        let h = home.path();
        let path = config_path(h);

        let first = run(h, &args)?;
        let stderr = String::from_utf8_lossy(&first.stderr);
        let stdout = String::from_utf8_lossy(&first.stdout);
        assert!(first.status.success(), "{args:?} failed: {stderr}");
        assert!(path.is_file(), "{args:?} did not create {}", path.display());
        parse_tokonomi_config(&fs::read_to_string(&path)?)?;
        assert_eq!(
            created_lines(&stderr),
            vec![format!("tokonomi: created config at {}", path.display())],
            "{args:?} stderr: {stderr}"
        );
        assert!(
            !stdout.contains("created config"),
            "{args:?} stdout: {stdout}"
        );
        if args[0] == "local" {
            serde_json::from_str::<serde_json::Value>(&stdout)?;
        }

        let bytes = fs::read(&path)?;
        let second = run(h, &args)?;
        assert!(second.status.success());
        assert!(created_lines(&String::from_utf8_lossy(&second.stderr)).is_empty());
        assert_eq!(
            fs::read(&path)?,
            bytes,
            "{args:?} rewrote an existing config"
        );
    }
    Ok(())
}

// Covers: R-INIT-7
#[test]
fn hub_serve_creates_initial_config_before_serving() -> TestResult {
    let home = TempDir::new()?;
    let h = home.path();
    let path = config_path(h);
    let mut child = tokonomi(h)
        .args(["hub", "serve"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    let start = Instant::now();
    while !path.exists() && start.elapsed() < Duration::from_secs(15) {
        if child.try_wait()?.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    assert!(
        path.is_file(),
        "hub serve did not create {}",
        path.display()
    );
    parse_tokonomi_config(&fs::read_to_string(&path)?)?;
    Ok(())
}

// Covers: R-INIT-8
#[test]
fn explicit_config_and_pricing_update_never_create_default_config() -> TestResult {
    let home = TempDir::new()?;
    let h = home.path();
    let missing = h.join("explicit-missing.json");

    let explicit = run(
        h,
        &["local", "--no-scan", "--config", &missing.to_string_lossy()],
    )?;
    assert!(!explicit.status.success());
    assert!(!missing.exists());
    assert!(!config_path(h).exists());

    let agent = run(
        h,
        &["agent", "status", "--config", &missing.to_string_lossy()],
    )?;
    assert!(!agent.status.success());
    assert!(!config_path(h).exists());

    let _ = run(h, &["pricing", "update"])?;
    assert!(!config_path(h).exists());
    Ok(())
}

// Covers: R-INIT-12
#[test]
fn local_and_agent_warn_and_continue_when_config_cannot_be_created() -> TestResult {
    for args in [
        vec!["agent", "status"],
        vec!["local", "--no-scan", "--json"],
    ] {
        let home = TempDir::new()?;
        let h = home.path();
        fs::write(h.join(".config"), "not a directory")?;
        let out = run(h, &args)?;
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?} must continue: {stderr}");
        assert!(
            stderr.contains(&config_path(h).display().to_string()),
            "{args:?} stderr must name the config path: {stderr}"
        );
        assert!(created_lines(&stderr).is_empty(), "{stderr}");
        assert!(h.join(".config").is_file());
        if args[0] == "local" {
            serde_json::from_str::<serde_json::Value>(&String::from_utf8_lossy(&out.stdout))?;
        }
    }
    Ok(())
}

// Covers: R-INIT-13
#[test]
fn hub_commands_exit_non_zero_when_config_cannot_be_created() -> TestResult {
    let args = ["hub", "serve"];
    let home = TempDir::new()?;
    let h = home.path();
    fs::write(h.join(".config"), "not a directory")?;
    let mut child = tokonomi(h)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    let status = wait_for_exit(&mut child, Duration::from_secs(20))?;
    if status.is_none() {
        let _ = child.kill();
    }
    let output = child.wait_with_output()?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    let status = status.ok_or_else(|| format!("{args:?} kept running: {stderr}"))?;
    assert!(!status.success(), "{args:?} must fail");
    assert!(
        stderr.contains(&config_path(h).display().to_string()),
        "{args:?} stderr must name the config path: {stderr}"
    );
    Ok(())
}

// Covers: R-INIT-15
#[test]
fn hub_db_path_prefers_flag_then_config_then_default() -> TestResult {
    let home = TempDir::new()?;
    let h = home.path();
    let share = h.join(".local/share/tokonomi");
    let explicit = h.join("explicit.sqlite");
    let configured = h.join("configured.sqlite");

    assert_eq!(
        resolve_hub_db_path(None, None, h),
        share.join("tokonomi.sqlite")
    );
    assert_eq!(resolve_hub_db_path(None, Some(&configured), h), configured);
    assert_eq!(
        resolve_hub_db_path(Some(&explicit), Some(&configured), h),
        explicit
    );
    Ok(())
}
