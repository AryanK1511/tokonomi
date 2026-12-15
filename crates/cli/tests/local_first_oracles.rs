#![cfg(feature = "hub")]

use std::error::Error;
use std::fs;
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpListener};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde_json::json;
use tempfile::TempDir;
use tokonomi_agent::watcher::ShutdownSignal;
use tokonomi_cli::cli::{CliError, run_cli, serve_hub_with_collector};
use tokonomi_hub::{AuditWriter, HubState, SystemClock};
use tokonomi_store::TokonomiStore;

type TestResult = Result<(), Box<dyn Error>>;

const CLAUDE_FIXTURE: &str = concat!(
    r#"{"type":"user","sessionId":"hub-local-s1","isSidechain":false,"timestamp":"2026-12-09T10:00:00Z","cwd":"/nonexistent/work/repo","message":{"role":"user","content":"hello from hub local collector"}}"#,
    "\n",
    r#"{"type":"assistant","sessionId":"hub-local-s1","isSidechain":false,"requestId":"hub-local-r1","timestamp":"2026-12-09T10:00:01Z","cwd":"/nonexistent/work/repo","message":{"id":"hub-local-m1","role":"assistant","model":"claude-opus-5-5","usage":{"input_tokens":1000,"output_tokens":200}}}"#,
    "\n",
);

fn free_loopback_addr() -> Result<SocketAddr, Box<dyn Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    drop(listener);
    Ok(addr)
}

fn tokonomi_bin(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_tokonomi"));
    cmd.env("HOME", home)
        .env("XDG_CACHE_HOME", home.join(".cache"))
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_DATA_HOME", home.join(".local/share"));
    cmd
}

fn write_claude_fixture(claude_dir: &Path) -> Result<(), Box<dyn Error>> {
    let proj_dir = claude_dir.join("proj-hub");
    fs::create_dir_all(&proj_dir)?;
    let log_path = proj_dir.join("session.jsonl");
    let mut file = fs::File::create(&log_path)?;
    file.write_all(CLAUDE_FIXTURE.as_bytes())?;
    file.sync_all()?;
    // Backdate mtime past the tail-flush threshold so startup capture flushes a Trace Chunk.
    let stale = SystemTime::now()
        .checked_sub(Duration::from_secs(600))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    file.set_modified(stale)?;
    Ok(())
}

fn wait_for_port_bound(
    addr: SocketAddr,
    child: Option<&mut Child>,
    timeout: Duration,
) -> Result<(), Box<dyn Error>> {
    let deadline = Instant::now() + timeout;
    let mut child = child;
    loop {
        if TcpListener::bind(addr).is_err() {
            return Ok(());
        }
        if let Some(ref mut proc) = child
            && let Some(status) = proc.try_wait()?
        {
            return Err(format!("hub process exited before binding {addr}: {status}").into());
        }
        if Instant::now() >= deadline {
            return Err(format!("timed out waiting for hub to bind {addr}").into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn terminate_and_wait(child: &mut Child) -> Result<std::process::Output, Box<dyn Error>> {
    if child.try_wait()?.is_none() {
        #[cfg(unix)]
        {
            let pid = child.id().to_string();
            let status = Command::new("kill").args(["-TERM", &pid]).status()?;
            assert!(status.success(), "failed to send SIGTERM to pid {pid}");
        }
        #[cfg(not(unix))]
        {
            let _ = child.kill();
        }
    }

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            return Err("tokonomi hub serve did not exit after SIGTERM".into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let status = child.wait()?;
    let mut stdout = Vec::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = out.read_to_end(&mut stdout);
    }
    let mut stderr = Vec::new();
    if let Some(mut err) = child.stderr.take() {
        let _ = err.read_to_end(&mut stderr);
    }
    Ok(std::process::Output {
        status,
        stdout,
        stderr,
    })
}

fn local_machine_last_seen_us(db_path: &Path) -> Result<Option<i64>, Box<dyn Error>> {
    let audit: AuditWriter = Arc::new(Mutex::new(Vec::new()));
    let hub = HubState::open(db_path, Arc::new(SystemClock), audit)?;
    let local_id = hub.local_machine_id().to_owned();
    let rec = hub
        .store()
        .list_machine_records()?
        .into_iter()
        .find(|m| m.machine_id == local_id)
        .ok_or("missing local machine record")?;
    Ok(rec.last_seen_at_us)
}

// Covers: R-HUB-8
#[test]
fn dashboard_subcommand_is_removed_from_help_and_rejected() -> TestResult {
    let help = run_cli(["tokonomi", "--help"])?;
    assert!(
        !help.contains("dashboard"),
        "`tokonomi --help` must omit `dashboard`: {help}"
    );
    assert!(
        help.contains("hub"),
        "`tokonomi --help` must document `hub`: {help}"
    );

    let err = run_cli(["tokonomi", "dashboard"])
        .err()
        .ok_or("expected `tokonomi dashboard` to be rejected as an unknown subcommand")?;
    let msg = err.to_string();
    assert!(
        msg.contains("unknown subcommand") && msg.contains("dashboard"),
        "expected unknown subcommand error for `dashboard`, got: {msg}"
    );

    let home = TempDir::new()?;
    let output = tokonomi_bin(home.path()).arg("dashboard").output()?;
    assert!(
        !output.status.success(),
        "binary `tokonomi dashboard` must exit non-zero"
    );
    Ok(())
}

// Covers: R-HUB-9, R-HUB-11
#[test]
fn hub_serve_collects_local_logs_by_default_without_reading_credentials_and_exits_on_sigterm()
-> TestResult {
    let home = TempDir::new()?;
    let claude_dir = home.path().join("claude-projects");
    write_claude_fixture(&claude_dir)?;

    let db_dir = home.path().join("explicit-data");
    fs::create_dir_all(&db_dir)?;
    let db_path = db_dir.join("explicit.sqlite");
    let addr = free_loopback_addr()?;

    let cfg_dir = home.path().join(".config/tokonomi");
    fs::create_dir_all(&cfg_dir)?;
    // Write a deliberately malformed/world-readable credentials.json that `agent run` would reject.
    let creds_path = cfg_dir.join("credentials.json");
    fs::write(&creds_path, "{ not valid json }")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&creds_path, fs::Permissions::from_mode(0o644))?;
    }

    let cfg_path = home.path().join("config.json");
    let cfg = json!({
        "sources": {
            "claude_code": { "enabled": true, "projects_dirs": [claude_dir] },
            "codex": { "enabled": false, "sessions_dirs": [] },
            "antigravity": { "enabled": false, "conversations_dirs": [] }
        },
        "capture": { "traces": true },
        "hub": {
            "server": { "url": format!("http://{addr}") }
        }
    });
    fs::write(&cfg_path, serde_json::to_string_pretty(&cfg)?)?;

    let mut child = tokonomi_bin(home.path())
        .args([
            "hub",
            "serve",
            "--db",
            &db_path.to_string_lossy(),
            "--config",
            &cfg_path.to_string_lossy(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let result: TestResult = (|| {
        wait_for_port_bound(addr, Some(&mut child), Duration::from_secs(5))?;

        // Wait for embedded local collection to populate usage into the explicit --db.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let store = TokonomiStore::open(&db_path)?;
            if !store.list_usage_events(None)?.is_empty()
                && !store.list_trace_chunks(None)?.is_empty()
                && store.local_machine_record()?.last_seen_at_us.is_some()
            {
                break;
            }
            if Instant::now() >= deadline {
                return Err(
                    "expected embedded local collector to ingest Claude fixture into explicit --db"
                        .into(),
                );
            }
            std::thread::sleep(Duration::from_millis(50));
        }

        // Verify exact usage totals, local Trace Chunk + sibling blob, and Local Machine telemetry.
        let store = TokonomiStore::open(&db_path)?;
        let events = store.list_usage_events(None)?;
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].1.tokens.input_tokens, 1000);
        assert_eq!(events[0].1.tokens.output_tokens, 200);

        let chunks = store.list_trace_chunks(None)?;
        assert!(
            !chunks.is_empty(),
            "expected local Trace Chunk in explicit --db"
        );
        let blob_path = db_dir.join(&chunks[0].blob_key);
        assert!(
            blob_path.is_file(),
            "expected sibling Trace Archive blob at {}",
            blob_path.display()
        );

        assert!(
            local_machine_last_seen_us(&db_path)?.is_some(),
            "expected Local Machine last_seen_at_us to be updated by embedded local collection"
        );
        Ok(())
    })();

    let output = terminate_and_wait(&mut child)?;
    result?;

    let stderr = String::from_utf8_lossy(&output.stderr);
    #[cfg(unix)]
    assert!(
        output.status.success(),
        "expected exit 0 on SIGTERM, got {:?}; stderr={stderr}",
        output.status
    );
    assert!(
        TcpListener::bind(addr).is_ok(),
        "port {addr} must be released after SIGTERM shutdown"
    );
    assert!(
        !stderr.contains("credentials.json"),
        "hub serve must ignore credentials.json, got stderr={stderr}"
    );
    Ok(())
}

// Covers: R-HUB-10
#[test]
fn hub_serve_disables_local_collection_with_no_scan_flag_or_config() -> TestResult {
    for mode in ["cli_flag", "config_false"] {
        let home = TempDir::new()?;
        let claude_dir = home.path().join("claude-projects");
        write_claude_fixture(&claude_dir)?;

        let db_path = home.path().join("tokonomi.sqlite");
        let addr = free_loopback_addr()?;
        let cfg_path = home.path().join("config.json");

        let hub_obj = if mode == "config_false" {
            json!({
                "server": { "url": format!("http://{addr}") },
                "local_collection": false
            })
        } else {
            json!({
                "server": { "url": format!("http://{addr}") }
            })
        };
        let cfg = json!({
            "sources": {
                "claude_code": { "enabled": true, "projects_dirs": [claude_dir] },
                "codex": { "enabled": false, "sessions_dirs": [] },
                "antigravity": { "enabled": false, "conversations_dirs": [] }
            },
            "hub": hub_obj
        });
        fs::write(&cfg_path, serde_json::to_string_pretty(&cfg)?)?;

        let mut args = vec![
            "hub".to_owned(),
            "serve".to_owned(),
            "--db".to_owned(),
            db_path.to_string_lossy().into_owned(),
            "--config".to_owned(),
            cfg_path.to_string_lossy().into_owned(),
        ];
        if mode == "cli_flag" {
            args.push("--no-scan".to_owned());
        }

        let mut child = tokonomi_bin(home.path())
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;

        let check: TestResult = (|| {
            wait_for_port_bound(addr, Some(&mut child), Duration::from_secs(5))?;
            // Give any unintended background scan time to run if it were started.
            std::thread::sleep(Duration::from_millis(400));
            assert!(
                TcpListener::bind(addr).is_err(),
                "{mode}: hub must stay bound and serving"
            );

            let store = TokonomiStore::open(&db_path)?;
            assert!(
                store.list_usage_events(None)?.is_empty(),
                "{mode}: local sources must not be scanned"
            );
            assert!(
                store.list_trace_chunks(None)?.is_empty(),
                "{mode}: no local trace chunks may be captured"
            );
            assert_eq!(
                local_machine_last_seen_us(&db_path)?,
                None,
                "{mode}: local machine last_seen_at_us must remain None when local collection is off"
            );
            Ok(())
        })();

        let output = terminate_and_wait(&mut child)?;
        check?;
        #[cfg(unix)]
        assert!(
            output.status.success(),
            "{mode}: expected exit 0 on SIGTERM, stderr={}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}

// Covers: R-HUB-11
#[test]
fn hub_serve_returns_bind_error_without_starting_collector_and_joins_on_shutdown() -> TestResult {
    // 1. Bind failure must return an error without starting the collector.
    let dir = TempDir::new()?;
    let occupied = TcpListener::bind("127.0.0.1:0")?;
    let occupied_addr = occupied.local_addr()?;
    let cfg_path = dir.path().join("config.json");
    fs::write(
        &cfg_path,
        json!({ "hub": { "server": { "url": format!("http://{occupied_addr}") } } }).to_string(),
    )?;
    let audit: AuditWriter = Arc::new(Mutex::new(Vec::new()));
    let hub = HubState::open(
        &dir.path().join("bind-fail.sqlite"),
        Arc::new(SystemClock),
        audit,
    )?
    .with_config(&cfg_path)?;

    let collector_started = Arc::new(AtomicBool::new(false));
    let started_clone = Arc::clone(&collector_started);
    let stderr_buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    let err = serve_hub_with_collector(
        hub,
        Some(Box::new(move |_shutdown| {
            started_clone.store(true, Ordering::SeqCst);
            Ok(())
        })),
        ShutdownSignal::new(),
        stderr_buf,
    )
    .err()
    .ok_or("expected bind failure error")?;
    assert!(
        err.to_string().contains(&occupied_addr.to_string()),
        "bind error should name {occupied_addr}: {err}"
    );
    assert!(
        !collector_started.load(Ordering::SeqCst),
        "local collector must not start when HTTP bind fails"
    );
    drop(occupied);

    // 2. Shutdown signal must stop both the HTTP server and the local collector and return Ok(()).
    let free_addr = free_loopback_addr()?;
    let cfg2_path = dir.path().join("config-ok.json");
    fs::write(
        &cfg2_path,
        json!({ "hub": { "server": { "url": format!("http://{free_addr}") } } }).to_string(),
    )?;
    let audit2: AuditWriter = Arc::new(Mutex::new(Vec::new()));
    let hub2 = HubState::open(
        &dir.path().join("shutdown-ok.sqlite"),
        Arc::new(SystemClock),
        audit2,
    )?
    .with_config(&cfg2_path)?;

    let shutdown = ShutdownSignal::new();
    let shutdown_trigger = shutdown.clone();
    let started = Arc::new(AtomicBool::new(false));
    let stopped = Arc::new(AtomicBool::new(false));
    let started_c = Arc::clone(&started);
    let stopped_c = Arc::clone(&stopped);
    let stderr_buf2: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));

    let server_thread = std::thread::spawn(move || {
        serve_hub_with_collector(
            hub2,
            Some(Box::new(move |sig| {
                started_c.store(true, Ordering::SeqCst);
                while !sig.is_triggered() {
                    std::thread::sleep(Duration::from_millis(10));
                }
                stopped_c.store(true, Ordering::SeqCst);
                Ok(())
            })),
            shutdown,
            stderr_buf2,
        )
    });

    wait_for_port_bound(free_addr, None, Duration::from_secs(5))?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !started.load(Ordering::SeqCst) {
        if Instant::now() >= deadline {
            shutdown_trigger.trigger();
            return Err("collector closure did not start after bind".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    shutdown_trigger.trigger();
    let serve_result = server_thread.join().map_err(|_| "serve thread panicked")?;
    serve_result?;
    assert!(
        stopped.load(Ordering::SeqCst),
        "embedded local collector must be joined cleanly before serve returns"
    );
    assert!(
        TcpListener::bind(free_addr).is_ok(),
        "port {free_addr} must be released after shutdown"
    );
    Ok(())
}

// Covers: R-HUB-12
#[test]
fn hub_serve_logs_collector_failure_to_stderr_and_keeps_serving_http() -> TestResult {
    let dir = TempDir::new()?;
    let addr = free_loopback_addr()?;
    let cfg_path = dir.path().join("config.json");
    fs::write(
        &cfg_path,
        json!({ "hub": { "server": { "url": format!("http://{addr}") } } }).to_string(),
    )?;
    let audit: AuditWriter = Arc::new(Mutex::new(Vec::new()));
    let hub = HubState::open(
        &dir.path().join("fault-isolation.sqlite"),
        Arc::new(SystemClock),
        audit,
    )?
    .with_config(&cfg_path)?;

    let shutdown = ShutdownSignal::new();
    let shutdown_trigger = shutdown.clone();
    let collector_failed = Arc::new(AtomicBool::new(false));
    let failed_c = Arc::clone(&collector_failed);
    let stderr_buf = Arc::new(Mutex::new(Vec::<u8>::new()));
    let stderr_writer: Arc<Mutex<dyn std::io::Write + Send>> = stderr_buf.clone();

    let server_thread = std::thread::spawn(move || {
        serve_hub_with_collector(
            hub,
            Some(Box::new(move |_sig| {
                failed_c.store(true, Ordering::SeqCst);
                Err(CliError::Args(
                    "simulated watcher startup failure".to_owned(),
                ))
            })),
            shutdown,
            stderr_writer,
        )
    });

    wait_for_port_bound(addr, None, Duration::from_secs(5))?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !collector_failed.load(Ordering::SeqCst) {
        if Instant::now() >= deadline {
            shutdown_trigger.trigger();
            return Err("collector closure did not run".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    // Verify the Hub stays running and holds its bound listener after the collector fails.
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        !server_thread.is_finished(),
        "Hub must continue serving HTTP after embedded collector failure"
    );
    assert!(
        TcpListener::bind(addr).is_err(),
        "Hub listener must remain bound after embedded collector failure"
    );

    shutdown_trigger.trigger();
    let serve_result = server_thread.join().map_err(|_| "serve thread panicked")?;
    serve_result?;

    let logged = String::from_utf8(stderr_buf.lock().map_err(|e| e.to_string())?.clone())?;
    assert!(
        logged.contains("simulated watcher startup failure"),
        "expected collector failure on stderr, got: {logged:?}"
    );
    Ok(())
}

// Covers: R-LFT-4, R-AUTH-20, R-INIT-15
#[test]
fn enroll_checks_the_configured_store_before_using_a_join_token() -> TestResult {
    let home = TempDir::new()?;
    let cfg = home.path().join(".config/tokonomi");
    fs::create_dir_all(&cfg)?;
    let addr = free_loopback_addr()?;
    let url = format!("http://{addr}");
    fs::write(
        cfg.join("config.json"),
        json!({
            "db_path": home.path().join("active.sqlite"),
            "hub": {"server": {"url": url}}
        })
        .to_string(),
    )?;
    // A leftover store at the default path has an unrelated local identity.
    TokonomiStore::open(&home.path().join(".local/share/tokonomi/tokonomi.sqlite"))?;
    let issued = tokonomi_bin(home.path())
        .args(["hub", "token", "create"])
        .output()?;
    let issued = String::from_utf8(issued.stdout)?;
    let token = issued
        .lines()
        .next()
        .and_then(|l| l.strip_prefix("Join token: "))
        .ok_or("missing token")?;
    let mut hub = tokonomi_bin(home.path())
        .args(["hub", "serve", "--no-scan"])
        .env("HTTPS_PROXY", "http://127.0.0.1:9")
        .stderr(Stdio::piped())
        .spawn()?;
    let result = (|| -> TestResult {
        wait_for_port_bound(addr, Some(&mut hub), Duration::from_secs(5))?;
        let args = ["agent", "enroll", &url, token];
        let local = tokonomi_bin(home.path()).args(args).output()?;
        let stderr = String::from_utf8(local.stderr)?;
        if local.status.success()
            || !stderr.contains("409")
            || cfg.join("credentials.json").exists()
        {
            return Err(format!(
                "expected local enrollment rejection without credentials: {stderr}"
            )
            .into());
        }
        let remote = TempDir::new()?;
        let output = tokonomi_bin(remote.path()).args(args).output()?;
        if !output.status.success() {
            return Err(String::from_utf8(output.stderr)?.into());
        }
        Ok(())
    })();
    terminate_and_wait(&mut hub)?;
    result
}

// Covers: R-HUB-9, R-CFG-9, R-LFT-7
#[test]
fn embedded_collector_uses_active_fleet_inventory_on_startup_and_reload() -> TestResult {
    let home = TempDir::new()?;
    let db = home.path().join("active.sqlite");
    let mut store = TokonomiStore::open(&db)?;
    store.create_remote_machine("m_remote", "remote", &[1; 32], 1)?;
    store.set_inventory("m_remote", &[serde_json::from_value(json!({
        "id": "foo", "name": "Foo", "color": "#112233", "capabilities": ["usage"], "status": "detected"
    }))?])?;
    let addr = free_loopback_addr()?;
    let path = home.path().join("config.json");
    let sources = home.path().join("logs");
    write_claude_fixture(&sources)?;
    let mut config = json!({
        "hub": {"server": {"url": format!("http://{addr}")}, "logging": {"tools":["foo"]}},
        "watcher": {"rescan_interval_secs": 1},
        "sources": {"claude_code": {"projects_dirs": []}}
    });
    fs::write(&path, config.to_string())?;
    let mut hub = tokonomi_bin(home.path())
        .args(["hub", "serve", "--db"])
        .arg(&db)
        .arg("--config")
        .arg(&path)
        .env("HTTPS_PROXY", "http://127.0.0.1:9")
        .stderr(Stdio::piped())
        .spawn()?;
    let result = (|| -> TestResult {
        wait_for_port_bound(addr, Some(&mut hub), Duration::from_secs(5))?;
        let deadline = Instant::now() + Duration::from_secs(5);
        while store.local_machine_record()?.last_seen_at_us.is_none() {
            if Instant::now() >= deadline {
                return Err("collector did not start".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        config["db_path"] = json!(home.path().join("ignored.sqlite"));
        config["sources"]["claude_code"]["projects_dirs"] = json!([sources]);
        fs::write(&path, config.to_string())?;
        let deadline = Instant::now() + Duration::from_secs(5);
        while store.list_usage_events(None)?.is_empty() {
            if Instant::now() >= deadline {
                return Err("collector failed to reload valid fleet policy and new sources".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    })();
    let output = terminate_and_wait(&mut hub)?;
    assert!(
        result.is_ok(),
        "{result:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!home.path().join("ignored.sqlite").exists());
    Ok(())
}
