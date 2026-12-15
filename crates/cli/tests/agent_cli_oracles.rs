use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use serde_json::Value;
use tokonomi_agent::auth::{Credentials, HubResponse, HubTransport};
use tokonomi_agent::service::{
    ServiceError, ServiceInstaller, ServicePlatform, ServiceSpec, render_launchd_plist,
    render_systemd_unit,
};
use tokonomi_cli::cli::run_agent_with;

const POLICY_CLAUDE_ONLY: &str = r#"{"collection_policy":{"traces":true,"tools":["claude_code"],"exclude_projects":[],"exclude_trace_projects":[]}}"#;

const CLAUDE_LINE: &str = concat!(
    r#"{"type":"assistant","sessionId":"s1","isSidechain":false,"requestId":"r1","timestamp":"2026-12-09T10:00:00Z","cwd":"/nonexistent/work/repo","message":{"id":"m1","role":"assistant","model":"claude-opus-5-5","usage":{"input_tokens":1000,"output_tokens":200}}}"#,
    "\n"
);

const CODEX_LINES: &str = concat!(
    r#"{"timestamp":"2026-12-09T10:00:00Z","type":"session_meta","payload":{"id":"0199a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b","cwd":"/w"}}"#,
    "\n",
    r#"{"timestamp":"2026-12-09T10:00:01Z","type":"turn_context","payload":{"model":"gpt-5"}}"#,
    "\n",
    r#"{"timestamp":"2026-12-09T10:00:02Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":10,"cached_input_tokens":0,"output_tokens":5,"reasoning_output_tokens":0,"total_tokens":15},"last_token_usage":{"input_tokens":10,"cached_input_tokens":0,"output_tokens":5,"reasoning_output_tokens":0,"total_tokens":15}}}}"#,
    "\n"
);

#[derive(Clone, Default)]
struct Recorder {
    urls: Arc<Mutex<Vec<String>>>,
    bodies: Arc<Mutex<Vec<String>>>,
    policy: &'static str,
}

impl HubTransport for Recorder {
    fn post(&self, url: &str, _bearer: Option<&str>, _body: &str) -> Result<HubResponse, String> {
        self.bodies
            .lock()
            .map_err(|e| e.to_string())?
            .push(_body.to_string());
        self.urls
            .lock()
            .map_err(|e| e.to_string())?
            .push(url.to_owned());
        Ok(HubResponse {
            status: 200,
            body: self.policy.to_owned(),
        })
    }

    fn post_bytes(
        &self,
        url: &str,
        bearer: Option<&str>,
        _headers: &[(&str, String)],
        _body: &[u8],
    ) -> Result<HubResponse, String> {
        self.post(url, bearer, "")
    }
}

#[derive(Default)]
struct RecordingInstaller(Mutex<Vec<ServiceSpec>>);

impl ServiceInstaller for RecordingInstaller {
    fn install(
        &self,
        _platform: ServicePlatform,
        spec: &ServiceSpec,
    ) -> Result<PathBuf, ServiceError> {
        if let Ok(mut specs) = self.0.lock() {
            specs.push(spec.clone());
        }
        Ok(PathBuf::from("/tmp/tokonomi-agent.service"))
    }
}

struct Fixture {
    dir: tempfile::TempDir,
    config: PathBuf,
    credentials: PathBuf,
}

impl Fixture {
    fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let dir = tempfile::TempDir::new()?;
        let claude = dir.path().join("claude/proj");
        let codex = dir.path().join("codex/2026/12/09");
        std::fs::create_dir_all(&claude)?;
        std::fs::create_dir_all(&codex)?;
        let hour_ago = SystemTime::now() - Duration::from_secs(3_600);
        let claude_file = claude.join("s1.jsonl");
        std::fs::write(&claude_file, CLAUDE_LINE)?;
        std::fs::File::options()
            .write(true)
            .open(&claude_file)?
            .set_modified(hour_ago)?;
        std::fs::write(
            codex.join("rollout-2026-12-09T10-00-00-0199a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b.jsonl"),
            CODEX_LINES,
        )?;
        let config = dir.path().join("config.json");
        std::fs::write(
            &config,
            serde_json::json!({
                "db_path": dir.path().join("tokonomi.sqlite"),
                "sources": {
                    "claude_code": { "projects_dirs": [dir.path().join("claude")] },
                    "codex": { "sessions_dirs": [dir.path().join("codex")] },
                    "antigravity": { "conversations_dirs": [dir.path().join("antigravity_missing")] }
                }
            })
            .to_string(),
        )?;
        let credentials = dir.path().join("credentials.json");
        Ok(Self {
            dir,
            config,
            credentials,
        })
    }

    fn enroll(&self) -> Result<(), Box<dyn std::error::Error>> {
        std::fs::write(
            &self.credentials,
            serde_json::to_string(&Credentials {
                hub_url: "https://hub.example.com".to_owned(),
                machine_id: "m_1".to_owned(),
                machine_secret: "tks_1".to_owned(),
            })?,
        )?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&self.credentials, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    }

    fn args(&self, command: &str, extra: &[&str]) -> Vec<String> {
        let mut args = vec![
            command.to_owned(),
            "--config".to_owned(),
            self.config.to_string_lossy().into_owned(),
        ];
        if command != "resync" {
            args.push("--credentials".to_owned());
            args.push(self.credentials.to_string_lossy().into_owned());
        }
        args.extend(extra.iter().map(|s| (*s).to_owned()));
        args
    }

    fn run(
        &self,
        recorder: &Recorder,
        command: &str,
        extra: &[&str],
    ) -> Result<String, Box<dyn std::error::Error>> {
        let transport = recorder.clone();
        Ok(run_agent_with(
            &self.args(command, extra),
            &move || Box::new(transport.clone()),
            &RecordingInstaller::default(),
        )?)
    }

    fn status(&self) -> Result<Value, Box<dyn std::error::Error>> {
        Ok(serde_json::from_str(&self.run(
            &Recorder::default(),
            "status",
            &["--json"],
        )?)?)
    }
}

fn path_ends_with(urls: &[String], suffix: &str) -> usize {
    urls.iter().filter(|u| u.ends_with(suffix)).count()
}

// Covers: R-AGNT-24
#[test]
fn run_once_without_credentials_scans_everything_and_sends_nothing()
-> Result<(), Box<dyn std::error::Error>> {
    let fx = Fixture::new()?;
    let recorder = Recorder::default();
    let out = fx.run(&recorder, "run", &["--once"])?;
    assert!(
        out.starts_with("Scanned 2 events; synced 0 events; uploaded 0 trace chunks"),
        "{out}"
    );
    assert!(recorder.urls.lock().map_err(|e| e.to_string())?.is_empty());
    Ok(())
}

// Covers: R-AGNT-24
#[test]
fn run_once_enrolled_scans_all_capture_tools_and_uploads_only_policy_tools()
-> Result<(), Box<dyn std::error::Error>> {
    let fx = Fixture::new()?;
    fx.enroll()?;
    let recorder = Recorder {
        policy: POLICY_CLAUDE_ONLY,
        ..Recorder::default()
    };
    let out = fx.run(&recorder, "run", &["--once"])?;
    assert!(
        out.starts_with("Scanned 2 events; synced 1 events; uploaded 1 trace chunks"),
        "{out}"
    );
    assert!(out.contains("watching 2 directories (1 missing)"), "{out}");
    let urls = recorder.urls.lock().map_err(|e| e.to_string())?.clone();
    assert!(
        urls.first()
            .is_some_and(|url| url.ends_with("/api/v1/agent/heartbeat"))
    );
    assert_eq!(path_ends_with(&urls, "/api/v1/agent/ingest"), 1);
    assert_eq!(path_ends_with(&urls, "/api/v1/agent/traces/chunks"), 1);
    Ok(())
}

// Covers: R-AGNT-25
#[test]
fn install_service_runs_agent_with_given_paths() -> Result<(), Box<dyn std::error::Error>> {
    let fx = Fixture::new()?;
    let installer = RecordingInstaller::default();
    let result = run_agent_with(
        &fx.args("install-service", &[]),
        &|| Box::new(Recorder::default()),
        &installer,
    );
    if ServicePlatform::current().is_none() {
        assert!(result.is_err());
        return Ok(());
    }
    assert!(result?.contains("Installed agent service"));
    let specs = installer.0.lock().map_err(|e| e.to_string())?.clone();
    let spec = specs.first().ok_or("installer called")?;
    assert_eq!(spec.config_path.as_deref(), Some(fx.config.as_path()));
    assert_eq!(
        spec.credentials_path.as_deref(),
        Some(fx.credentials.as_path())
    );

    let plist = render_launchd_plist(spec);
    for needle in [
        "sh.tokonomi.agent",
        "RunAtLoad",
        "KeepAlive",
        "<string>agent</string>",
        "<string>run</string>",
    ] {
        assert!(plist.contains(needle), "{needle} missing from {plist}");
    }
    let unit = render_systemd_unit(spec);
    assert!(unit.contains("Restart=on-failure"));
    assert!(unit.contains(" agent run --config "));
    assert!(unit.contains(&format!("--credentials {}", fx.credentials.display())));
    Ok(())
}

// Covers: R-AGNT-26
#[test]
fn status_reports_enrollment_queue_and_directories() -> Result<(), Box<dyn std::error::Error>> {
    let fx = Fixture::new()?;
    let before = fx.status()?;
    assert_eq!(before["enrolled"], false);
    assert_eq!(before["queue"]["total_events"], 0);
    assert_eq!(
        before["watched_directories"].as_array().map(Vec::len),
        Some(2)
    );
    assert_eq!(
        before["missing_directories"].as_array().map(Vec::len),
        Some(1)
    );

    fx.enroll()?;
    fx.run(
        &Recorder {
            policy: POLICY_CLAUDE_ONLY,
            ..Recorder::default()
        },
        "run",
        &["--once"],
    )?;
    let after = fx.status()?;
    assert_eq!(after["enrolled"], true);
    assert_eq!(after["machine_id"], "m_1");
    assert_eq!(after["queue"]["synced_events"], 1);
    let text = fx.run(&Recorder::default(), "status", &[])?;
    assert!(
        text.contains("Enrollment: enrolled (machine_id=m_1"),
        "{text}"
    );
    assert!(
        text.contains("Queue: 2 total (1 synced, 1 unsynced)"),
        "{text}"
    );
    Ok(())
}

// Covers: R-AGNT-27
#[test]
fn resync_resets_synced_rows() -> Result<(), Box<dyn std::error::Error>> {
    let fx = Fixture::new()?;
    fx.enroll()?;
    fx.run(
        &Recorder {
            policy: POLICY_CLAUDE_ONLY,
            ..Recorder::default()
        },
        "run",
        &["--once"],
    )?;
    let out = fx.run(&Recorder::default(), "resync", &[])?;
    assert_eq!(out, "Reset sync state for 2 events\n");
    assert_eq!(fx.status()?["queue"]["synced_events"], 0);
    assert!(Path::new(&fx.dir.path().join("tokonomi.sqlite")).exists());
    Ok(())
}

// Covers: R-INT-3 R-DISC-1 R-DISC-4 R-MAN-3 R-LFT-9 R-LFT-11 R-AGNT-24 INV-3
#[test]
fn custom_source_heartbeat_and_usage_are_scoped_and_never_upload_raw_traces()
-> Result<(), Box<dyn std::error::Error>> {
    let fx = Fixture::new()?;
    fx.enroll()?;
    let root = fx.dir.path();
    let def = root.join("integrations/fourth");
    std::fs::create_dir_all(&def)?;
    std::fs::write(
        def.join("manifest.json"),
        include_str!("../../integrations/tests/fixtures/fourth/manifest.json"),
    )?;
    let selected = root.join("CANARY_PATH");
    std::fs::create_dir(&selected)?;
    let path = selected.join("raw.jsonl");
    std::fs::write(
        &path,
        include_str!("../../integrations/tests/fixtures/fourth/log.jsonl"),
    )?;
    std::fs::File::options()
        .write(true)
        .open(&path)?
        .set_modified(SystemTime::now() - Duration::from_secs(3600))?;
    std::fs::write(&fx.config,serde_json::json!({"db_path":root.join("tokonomi.sqlite"),"sources":{"fourth":{"dirs":[selected]}}}).to_string())?;
    let blocked = Recorder {
        policy: POLICY_CLAUDE_ONLY,
        ..Recorder::default()
    };
    fx.run(&blocked, "run", &["--once"])?;
    assert_eq!(fx.status()?["queue"]["unsynced_events"], 2);
    let rec = Recorder {
        policy: r#"{"collection_policy":{"tools":["fourth"],"traces":true}}"#,
        ..Recorder::default()
    };
    fx.run(&rec, "run", &["--once"])?;
    assert_eq!(fx.status()?["queue"]["synced_events"], 2);
    let bodies = rec.bodies.lock().map_err(|_| "bodies")?;
    let all = bodies.join("\n");
    for disallowed in [
        "CANARY",
        "/work/private",
        "/result/id",
        "manifest",
        "tks_",
        "raw.jsonl",
    ] {
        assert!(!all.contains(disallowed), "{disallowed}");
    }
    let heartbeat = bodies
        .iter()
        .rev()
        .filter_map(|b| serde_json::from_str::<Value>(b).ok())
        .find(|v| v["integrations"].is_array())
        .ok_or("missing heartbeat inventory")?;
    let fourth = heartbeat["integrations"]
        .as_array()
        .ok_or("inventory")?
        .iter()
        .find(|v| v["id"] == "fourth")
        .ok_or("missing fourth")?;
    assert_eq!(fourth["name"], "Fourth Studio");
    assert_eq!(fourth["capabilities"], serde_json::json!(["usage"]));
    let ingest = bodies
        .iter()
        .filter_map(|b| serde_json::from_str::<Value>(b).ok())
        .find(|v| v["events"].is_array())
        .ok_or("missing ingest")?;
    assert_eq!(ingest["events"][0]["provider"], "gateway");
    let store = tokonomi_store::TokonomiStore::open(&root.join("tokonomi.sqlite"))?;
    assert!(store.list_trace_chunks(None)?.is_empty());
    assert_eq!(store.list_sessions(None)?.len(), 1);
    Ok(())
}

// Covers: R-DISC-1 R-DISC-2 R-DISC-3 R-VIEW-3 R-INT-4
#[test]
fn failed_source_keeps_cursor_and_reports_only_a_status_code_until_recovery()
-> Result<(), Box<dyn std::error::Error>> {
    let fx = Fixture::new()?;
    fx.enroll()?;
    let root = fx.dir.path();
    let ag = root.join("antigravity_missing");
    std::fs::create_dir(&ag)?;
    let path = ag.join("PRIVATE_FILE.db");
    let db = rusqlite::Connection::open(&path)?;
    db.execute_batch("CREATE TABLE steps(idx INTEGER PRIMARY KEY,metadata BLOB);
 CREATE TABLE gen_metadata(idx INTEGER PRIMARY KEY,data BLOB); INSERT INTO gen_metadata VALUES(7,x'0A0422021001');")?;
    let run = || -> Result<Value, Box<dyn std::error::Error>> {
        let rec = Recorder {
            policy: POLICY_CLAUDE_ONLY,
            ..Recorder::default()
        };
        fx.run(&rec, "run", &["--once"])?;
        let bodies = rec.bodies.lock().map_err(|_| "requests")?;
        let heartbeat = bodies
            .iter()
            .rev()
            .filter_map(|b| serde_json::from_str::<Value>(b).ok())
            .find(|v| v["integrations"].is_array())
            .ok_or("missing heartbeat inventory")?;
        assert!(!heartbeat.to_string().contains("PRIVATE_FILE"));
        Ok(heartbeat["integrations"]
            .as_array()
            .ok_or("inventory")?
            .iter()
            .find(|i| i["id"] == "antigravity")
            .ok_or("ag")?
            .clone())
    };
    let first = run()?;
    assert!(first["last_success_us"].is_i64());
    let store = tokonomi_store::TokonomiStore::open(&root.join("tokonomi.sqlite"))?;
    let cursor = || store.get_source_cursor(&path.to_string_lossy());
    let saved = cursor()?.ok_or("ag cursor")?;
    assert_eq!(saved.last_row_idx, Some(7));
    db.execute_batch("ALTER TABLE gen_metadata RENAME TO broken;")?;
    std::fs::write(
        root.join("claude/proj/s2.jsonl"),
        CLAUDE_LINE.replace("s1", "s2"),
    )?;
    let failed = run()?;
    assert_eq!(failed["status"], "error");
    assert!(
        failed["error"]
            .as_str()
            .is_some_and(|e| e.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
    );
    assert_eq!(failed["last_success_us"], first["last_success_us"]);
    assert_eq!(cursor()?, Some(saved));
    assert!(
        store
            .list_sessions(None)?
            .iter()
            .any(|s| s.session_id == "s2")
    );
    db.execute_batch("ALTER TABLE broken RENAME TO gen_metadata; INSERT INTO gen_metadata VALUES(8,x'0A0422021001');")?;
    let recovered = run()?;
    assert_eq!(recovered["status"], "detected");
    assert_eq!(recovered["error"], Value::Null);
    assert!(recovered["last_success_us"].as_i64() > first["last_success_us"].as_i64());
    assert_eq!(cursor()?.ok_or("ag cursor")?.last_row_idx, Some(8));
    Ok(())
}

#[path = "contracts/concurrent.rs"]
mod concurrent;
