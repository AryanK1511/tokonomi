use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde_json::Value;
use tempfile::TempDir;
use tokonomi_agent::auth::{Credentials, HubResponse, HubTransport};
#[cfg(feature = "hub")]
use tokonomi_agent::service::{
    HUB_LAUNCHD_LABEL, render_hub_launchd_plist, render_hub_systemd_unit,
};
use tokonomi_agent::service::{
    HubServiceSpec, ServiceError, ServiceInstaller, ServicePlatform, ServiceSpec,
};
#[cfg(feature = "hub")]
use tokonomi_cli::cli::run_hub_with;
use tokonomi_cli::cli::{run_agent_with, run_cli};

#[derive(Clone)]
struct RecordedCall {
    url: String,
    body: String,
    headers: Vec<(String, String)>,
}

#[derive(Clone)]
struct PolicyRecorder {
    calls: Arc<Mutex<Vec<RecordedCall>>>,
    policy: String,
}

impl PolicyRecorder {
    fn new(policy: &str) -> Self {
        Self {
            calls: Arc::default(),
            policy: policy.to_owned(),
        }
    }

    fn calls(&self) -> Vec<RecordedCall> {
        self.calls.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

impl HubTransport for PolicyRecorder {
    fn post(&self, url: &str, _bearer: Option<&str>, body: &str) -> Result<HubResponse, String> {
        if let Ok(mut guard) = self.calls.lock() {
            guard.push(RecordedCall {
                url: url.to_owned(),
                body: body.to_owned(),
                headers: Vec::new(),
            });
        }
        Ok(HubResponse {
            status: 200,
            body: self.policy.clone(),
        })
    }

    fn post_bytes(
        &self,
        url: &str,
        _bearer: Option<&str>,
        headers: &[(&str, String)],
        _body: &[u8],
    ) -> Result<HubResponse, String> {
        if let Ok(mut guard) = self.calls.lock() {
            guard.push(RecordedCall {
                url: url.to_owned(),
                body: String::new(),
                headers: headers
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), v.clone()))
                    .collect(),
            });
        }
        Ok(HubResponse {
            status: 200,
            body: self.policy.clone(),
        })
    }
}

#[derive(Default)]
struct RecordingInstaller {
    hub_specs: Mutex<Vec<HubServiceSpec>>,
}

impl ServiceInstaller for RecordingInstaller {
    fn install(
        &self,
        _platform: ServicePlatform,
        _spec: &ServiceSpec,
    ) -> Result<PathBuf, ServiceError> {
        Ok(PathBuf::from("/tmp/tokonomi-agent.service"))
    }

    fn install_hub(
        &self,
        _platform: ServicePlatform,
        spec: &HubServiceSpec,
    ) -> Result<PathBuf, ServiceError> {
        if let Ok(mut specs) = self.hub_specs.lock() {
            specs.push(spec.clone());
        }
        Ok(PathBuf::from("/tmp/tokonomi-hub.service"))
    }
}

fn make_git_repo(root: &Path, name: &str, origin_url: &str) -> Result<PathBuf, std::io::Error> {
    let repo = root.join(name);
    std::fs::create_dir_all(repo.join(".git"))?;
    std::fs::write(
        repo.join(".git/config"),
        format!("[remote \"origin\"]\n\turl = {origin_url}\n"),
    )?;
    Ok(repo)
}

fn write_old_file(path: &Path, content: &str) -> Result<(), std::io::Error> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, content)?;
    let hour_ago = SystemTime::now() - Duration::from_secs(3_600);
    std::fs::File::options()
        .write(true)
        .open(path)?
        .set_modified(hour_ago)?;
    Ok(())
}

// Covers: R-POL-6
#[test]
fn agent_run_once_enforces_exclude_projects_and_exclude_trace_projects()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let repo_excluded = make_git_repo(
        dir.path(),
        "repo-excluded",
        "https://github.com/acme/secret.git",
    )?;
    let repo_no_traces = make_git_repo(
        dir.path(),
        "repo-no-traces",
        "https://github.com/acme/no-traces.git",
    )?;
    let repo_public = make_git_repo(
        dir.path(),
        "repo-public",
        "https://github.com/acme/public.git",
    )?;

    let claude = dir.path().join("claude/proj");
    let make_claude_line = |sid: &str, req: &str, cwd: &Path| {
        serde_json::json!({
            "type": "assistant",
            "sessionId": sid,
            "isSidechain": false,
            "requestId": req,
            "timestamp": "2026-12-09T10:00:00Z",
            "cwd": cwd.to_string_lossy(),
            "message": {
                "id": format!("m-{req}"),
                "role": "assistant",
                "model": "claude-opus-5-5",
                "usage": { "input_tokens": 100, "output_tokens": 20 }
            }
        })
        .to_string()
            + "\n"
    };
    write_old_file(
        &claude.join("sess-secret.jsonl"),
        &make_claude_line("sess-secret", "r-sec", &repo_excluded),
    )?;
    write_old_file(
        &claude.join("sess-notrace.jsonl"),
        &make_claude_line("sess-notrace", "r-nt", &repo_no_traces),
    )?;
    write_old_file(
        &claude.join("sess-public.jsonl"),
        &make_claude_line("sess-public", "r-pub", &repo_public),
    )?;

    // Subagent without cwd under sess-notrace must inherit no-traces and NOT ship trace chunks.
    write_old_file(
        &claude.join("sess-notrace/subagents/agent-sub.jsonl"),
        concat!(
            r#"{"type":"user","sessionId":"sess-notrace","message":{"role":"user","content":"subagent prompt"}}"#,
            "\n"
        ),
    )?;

    let config = dir.path().join("config.json");
    std::fs::write(
        &config,
        serde_json::json!({
            "db_path": dir.path().join("tokonomi.sqlite"),
            "sources": {
                "claude_code": { "projects_dirs": [dir.path().join("claude")] },
                "codex": { "sessions_dirs": [dir.path().join("codex-empty")] },
                "antigravity": { "conversations_dirs": [] }
            }
        })
        .to_string(),
    )?;

    let creds = dir.path().join("credentials.json");
    std::fs::write(
        &creds,
        serde_json::to_string(&Credentials {
            hub_url: "https://hub.example.com".to_owned(),
            machine_id: "m_1".to_owned(),
            machine_secret: "tks_1".to_owned(),
        })?,
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&creds, std::fs::Permissions::from_mode(0o600))?;
    }

    let policy = serde_json::json!({
        "collection_policy": {
            "traces": true,
            "tools": ["claude_code", "codex", "antigravity"],
            "exclude_projects": ["github.com/acme/secret"],
            "exclude_trace_projects": ["github.com/acme/no-traces"],
            "redaction": { "enabled": true, "extra_patterns": [] }
        }
    })
    .to_string();
    let recorder = PolicyRecorder::new(&policy);
    let transport = recorder.clone();
    let args = vec![
        "run".to_owned(),
        "--once".to_owned(),
        "--config".to_owned(),
        config.to_string_lossy().into_owned(),
        "--credentials".to_owned(),
        creds.to_string_lossy().into_owned(),
    ];
    let out = run_agent_with(
        &args,
        &move || Box::new(transport.clone()),
        &RecordingInstaller::default(),
    )?;

    // 3 scanned, 2 synced (public + no-traces; secret excluded), 1 trace chunk (public only).
    assert!(
        out.starts_with("Scanned 3 events; synced 2 events; uploaded 1 trace chunks"),
        "{out}"
    );

    let calls = recorder.calls();
    let ingests: Vec<&RecordedCall> = calls
        .iter()
        .filter(|c| c.url.ends_with("/api/v1/agent/ingest"))
        .collect();
    assert_eq!(ingests.len(), 1);
    let ingest_json: Value = serde_json::from_str(&ingests[0].body)?;
    let synced_projects: Vec<&str> = ingest_json["events"]
        .as_array()
        .ok_or("events array")?
        .iter()
        .filter_map(|e| e["project"].as_str())
        .collect();
    assert!(synced_projects.contains(&"github.com/acme/public"));
    assert!(synced_projects.contains(&"github.com/acme/no-traces"));
    assert!(!synced_projects.contains(&"github.com/acme/secret"));

    let chunks: Vec<&RecordedCall> = calls
        .iter()
        .filter(|c| c.url.ends_with("/api/v1/agent/traces/chunks"))
        .collect();
    assert_eq!(chunks.len(), 1);
    let shipped_session = chunks[0]
        .headers
        .iter()
        .find(|(k, _)| k == "X-Tokonomi-Session-Id")
        .map(|(_, v)| v.as_str());
    assert_eq!(shipped_session, Some("sess-public"));
    Ok(())
}

// Covers: R-POL-9
#[cfg(unix)]
#[test]
fn agent_run_exits_cleanly_with_summary_on_sigterm() -> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let claude = dir.path().join("claude");
    std::fs::create_dir_all(&claude)?;
    let db_path = dir.path().join("tokonomi.sqlite");
    let cfg_path = dir.path().join("config.json");
    std::fs::write(
        &cfg_path,
        serde_json::json!({
            "db_path": db_path,
            "sources": {
                "claude_code": { "projects_dirs": [claude] },
                "codex": { "sessions_dirs": [dir.path().join("codex-missing")] },
                "antigravity": { "conversations_dirs": [] }
            }
        })
        .to_string(),
    )?;

    let mut child = Command::new(env!("CARGO_BIN_EXE_tokonomi"))
        .args([
            "agent",
            "run",
            "--config",
            &cfg_path.to_string_lossy(),
            "--credentials",
            &dir.path().join("missing-creds.json").to_string_lossy(),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    // Wait for startup scan to initialize the SQLite database (and signal handler).
    let deadline = Instant::now() + Duration::from_secs(10);
    while !db_path.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(
        db_path.exists(),
        "agent did not initialize local store in time"
    );
    // Give LiveWatcher a brief beat to enter its event loop after startup scan.
    std::thread::sleep(Duration::from_millis(100));

    let pid = child.id().to_string();
    let kill_status = Command::new("kill").args(["-TERM", &pid]).status()?;
    assert!(kill_status.success(), "failed to deliver SIGTERM");

    let wait_deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        if Instant::now() >= wait_deadline {
            let _ = child.kill();
            return Err("tokonomi agent run did not exit after SIGTERM".into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }

    let output = child.wait_with_output()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "expected exit 0 after SIGTERM, got {:?}; stdout={stdout:?}; stderr={stderr:?}",
        output.status
    );
    assert!(
        stdout.contains("Agent stopped after 1 startup"),
        "expected run summary on stdout, got: {stdout:?} (stderr={stderr:?})"
    );
    Ok(())
}

// Covers: R-POL-10
#[cfg(feature = "hub")]
#[test]
fn hub_install_service_cli_passes_config_and_db_to_installer()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let cfg = dir.path().join("config.json");
    let db = dir.path().join("tokonomi.sqlite");
    let installer = RecordingInstaller::default();
    let args = vec![
        "install-service".to_owned(),
        "--config".to_owned(),
        cfg.to_string_lossy().into_owned(),
        "--db".to_owned(),
        db.to_string_lossy().into_owned(),
    ];
    let result = run_hub_with(&args, &installer);
    if ServicePlatform::current().is_none() {
        assert!(result.is_err());
        return Ok(());
    }
    let out = result?;
    assert!(out.contains("Installed hub service"), "{out}");

    let specs = installer
        .hub_specs
        .lock()
        .map_err(|e| e.to_string())?
        .clone();
    let spec = specs.first().ok_or("hub installer not called")?;
    assert_eq!(spec.config_path.as_deref(), Some(cfg.as_path()));
    assert_eq!(spec.db_path.as_deref(), Some(db.as_path()));
    assert!(
        !spec.no_scan,
        "default install-service must not set no_scan"
    );

    let plist = render_hub_launchd_plist(spec);
    assert!(plist.contains(HUB_LAUNCHD_LABEL), "{plist}");
    assert!(plist.contains("<string>hub</string>"), "{plist}");
    assert!(plist.contains("<string>serve</string>"), "{plist}");
    assert!(!plist.contains("--no-scan"), "{plist}");
    assert!(
        plist.contains(&cfg.to_string_lossy().into_owned()),
        "{plist}"
    );
    assert!(
        plist.contains(&db.to_string_lossy().into_owned()),
        "{plist}"
    );

    let unit = render_hub_systemd_unit(spec);
    assert!(unit.contains("Restart=on-failure"), "{unit}");
    assert!(unit.contains(" hub serve --config "), "{unit}");
    assert!(unit.contains(&format!("--db {}", db.display())), "{unit}");
    assert!(!unit.contains("--no-scan"), "{unit}");

    let headless_args = vec![
        "install-service".to_owned(),
        "--config".to_owned(),
        cfg.to_string_lossy().into_owned(),
        "--db".to_owned(),
        db.to_string_lossy().into_owned(),
        "--no-scan".to_owned(),
    ];
    let headless_out = run_hub_with(&headless_args, &installer)?;
    assert!(
        headless_out.contains("Installed hub service"),
        "{headless_out}"
    );
    let specs = installer
        .hub_specs
        .lock()
        .map_err(|e| e.to_string())?
        .clone();
    let headless_spec = specs.last().ok_or("headless hub installer not called")?;
    assert!(
        headless_spec.no_scan,
        "install-service --no-scan must set spec.no_scan"
    );
    let headless_plist = render_hub_launchd_plist(headless_spec);
    assert!(
        headless_plist.contains("<string>--no-scan</string>"),
        "{headless_plist}"
    );
    let headless_unit = render_hub_systemd_unit(headless_spec);
    assert!(headless_unit.contains(" --no-scan"), "{headless_unit}");
    Ok(())
}

// Covers: R-POL-11
#[test]
fn cli_help_lists_all_hub_subcommands() -> Result<(), Box<dyn std::error::Error>> {
    for flag in ["--help", "-h", "help"] {
        let out = run_cli(["tokonomi", flag])?;
        for needle in [
            "serve",
            "token create",
            "machine list",
            "machine revoke",
            "traces reindex",
            "traces delete",
            "install-service",
        ] {
            assert!(
                out.contains(needle),
                "`tokonomi {flag}` missing `{needle}`:\n{out}"
            );
        }
    }
    Ok(())
}
