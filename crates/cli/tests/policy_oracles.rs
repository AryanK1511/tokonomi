use std::collections::VecDeque;
use std::error::Error;
use std::path::PathBuf;
#[cfg(feature = "hub")]
use std::process::Command;
use std::sync::{Arc, Mutex};

use serde_json::json;
use tempfile::TempDir;
use tokonomi_agent::auth::{AgentEndpoint, Credentials, HubClient, HubResponse, HubTransport};
use tokonomi_agent::service::{ServiceError, ServiceInstaller, ServicePlatform, ServiceSpec};
use tokonomi_cli::cli::run_agent_with;
use tokonomi_core::model::Tool;
use tokonomi_store::TokonomiStore;

type TestResult = Result<(), Box<dyn Error>>;

#[derive(Clone, Default)]
struct FakeTransport {
    responses: Arc<Mutex<VecDeque<HubResponse>>>,
    urls: Arc<Mutex<Vec<String>>>,
}

impl FakeTransport {
    fn with(bodies: Vec<String>) -> Self {
        let responses = bodies
            .into_iter()
            .map(|body| HubResponse { status: 200, body })
            .collect();
        Self {
            responses: Arc::new(Mutex::new(responses)),
            urls: Arc::default(),
        }
    }

    fn paths(&self) -> Vec<String> {
        self.urls
            .lock()
            .map(|u| {
                u.iter()
                    .map(|url| url.trim_start_matches("https://hub.example.com").to_owned())
                    .collect()
            })
            .unwrap_or_default()
    }
}

impl HubTransport for FakeTransport {
    fn post(&self, url: &str, _bearer: Option<&str>, _body: &str) -> Result<HubResponse, String> {
        if let Ok(mut urls) = self.urls.lock() {
            urls.push(url.to_owned());
        }
        self.responses
            .lock()
            .map_err(|e| e.to_string())?
            .pop_front()
            .ok_or_else(|| "no scripted response".to_owned())
    }
}

fn policy_body(traces: bool) -> String {
    json!({
        "collection_policy": {
            "traces": traces,
            "tools": ["claude_code", "codex", "antigravity"],
            "exclude_projects": [],
            "exclude_trace_projects": []
        }
    })
    .to_string()
}

fn client(transport: &FakeTransport) -> Result<HubClient, Box<dyn Error>> {
    Ok(HubClient::new(
        Credentials {
            hub_url: "https://hub.example.com".to_owned(),
            machine_id: "m_AAAAAAAAAAAAAAAAAAAAAA".to_owned(),
            machine_secret: format!("tks_{}", "A".repeat(43)),
        },
        Box::new(transport.clone()),
        false,
    )?)
}

const HEARTBEAT: &str = "/api/v1/agent/heartbeat";
const INGEST: &str = "/api/v1/agent/ingest";
const TRACES: &str = "/api/v1/agent/traces/chunks";

// Covers: R-CFG-30
#[test]
fn agent_sends_no_uploads_before_receiving_a_collection_policy() -> TestResult {
    let transport = FakeTransport::with(vec![policy_body(true), policy_body(true)]);
    let mut hub = client(&transport)?;
    assert!(hub.post(AgentEndpoint::Ingest, "{}").is_err());
    assert!(hub.post(AgentEndpoint::TraceChunks, "{}").is_err());
    assert!(transport.paths().is_empty());

    hub.post(AgentEndpoint::Heartbeat, "{}")?;
    hub.post(AgentEndpoint::Ingest, "{}")?;
    assert_eq!(transport.paths(), [HEARTBEAT, INGEST]);
    Ok(())
}

// Covers: R-CFG-32
#[test]
fn agent_sends_no_trace_chunks_while_traces_are_off() -> TestResult {
    let transport = FakeTransport::with(vec![
        policy_body(false),
        policy_body(false),
        policy_body(true),
        policy_body(true),
    ]);
    let mut hub = client(&transport)?;
    hub.post(AgentEndpoint::Heartbeat, "{}")?;
    assert!(hub.post(AgentEndpoint::TraceChunks, "{}").is_err());
    hub.post(AgentEndpoint::Ingest, "{}")?;
    assert_eq!(transport.paths(), [HEARTBEAT, INGEST]);

    hub.post(AgentEndpoint::Heartbeat, "{}")?;
    hub.post(AgentEndpoint::TraceChunks, "{}")?;
    assert_eq!(transport.paths(), [HEARTBEAT, INGEST, HEARTBEAT, TRACES]);
    Ok(())
}

// Covers: R-CFG-31
#[test]
fn agent_scans_policy_excluded_tools_locally_but_never_uploads_them() -> TestResult {
    let dir = TempDir::new()?;
    let claude = dir.path().join("claude/proj");
    let codex = dir.path().join("codex/2026/12/09");
    std::fs::create_dir_all(&claude)?;
    std::fs::create_dir_all(&codex)?;
    std::fs::write(
        claude.join("s1.jsonl"),
        concat!(
            r#"{"type":"assistant","sessionId":"s1","isSidechain":false,"requestId":"r1","timestamp":"2026-12-09T10:00:00Z","message":{"id":"m1","role":"assistant","model":"claude-opus-5-5","usage":{"input_tokens":1000,"output_tokens":200}}}"#,
            "\n"
        ),
    )?;
    std::fs::write(
        codex.join("rollout-2026-12-09T10-00-00-0199a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b.jsonl"),
        concat!(
            r#"{"timestamp":"2026-12-09T10:00:00Z","type":"session_meta","payload":{"id":"0199a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b","cwd":"/w"}}"#,
            "\n",
            r#"{"timestamp":"2026-12-09T10:00:01Z","type":"turn_context","payload":{"model":"gpt-5"}}"#,
            "\n",
            r#"{"timestamp":"2026-12-09T10:00:02Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":10,"cached_input_tokens":0,"output_tokens":5,"reasoning_output_tokens":0,"total_tokens":15},"last_token_usage":{"input_tokens":10,"cached_input_tokens":0,"output_tokens":5,"reasoning_output_tokens":0,"total_tokens":15}}}}"#,
            "\n"
        ),
    )?;
    let db = dir.path().join("tokonomi.sqlite");
    let config = dir.path().join("config.json");
    std::fs::write(
        &config,
        json!({
            "db_path": db,
            "sources": {
                "claude_code": { "projects_dirs": [dir.path().join("claude")] },
                "codex": { "sessions_dirs": [dir.path().join("codex")] },
                "antigravity": { "conversations_dirs": [] }
            }
        })
        .to_string(),
    )?;
    let credentials = dir.path().join("credentials.json");
    std::fs::write(
        &credentials,
        serde_json::to_string(&Credentials {
            hub_url: "https://hub.example.com".to_owned(),
            machine_id: "m_AAAAAAAAAAAAAAAAAAAAAA".to_owned(),
            machine_secret: format!("tks_{}", "A".repeat(43)),
        })?,
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&credentials, std::fs::Permissions::from_mode(0o600))?;
    }

    let claude_only = json!({
        "collection_policy": {
            "traces": true,
            "tools": ["claude_code"],
            "exclude_projects": [],
            "exclude_trace_projects": []
        }
    })
    .to_string();
    let transport = FakeTransport::with(vec![claude_only; 8]);
    let factory = transport.clone();
    let out = run_agent_with(
        &[
            "run".to_owned(),
            "--once".to_owned(),
            "--config".to_owned(),
            config.to_string_lossy().into_owned(),
            "--credentials".to_owned(),
            credentials.to_string_lossy().into_owned(),
        ],
        &move || Box::new(factory.clone()),
        &NoInstaller,
    )?;
    assert!(
        out.starts_with("Scanned 2 events; synced 1 events"),
        "{out}"
    );
    let paths = transport.paths();
    assert_eq!(paths.first().map(String::as_str), Some(HEARTBEAT));
    assert_eq!(
        paths
            .iter()
            .filter(|p| p.as_str() != HEARTBEAT)
            .collect::<Vec<_>>(),
        [INGEST]
    );

    let store = TokonomiStore::open(&db)?;
    let local = store.local_machine_id()?;
    let stored: Vec<Tool> = store
        .list_usage_events(Some(&local))?
        .into_iter()
        .map(|(_, e)| e.tool)
        .collect();
    assert!(stored.contains(&Tool::ClaudeCode));
    assert!(stored.contains(&Tool::Codex));
    let unsynced: Vec<Tool> = store
        .list_local_unsynced_events(10)?
        .into_iter()
        .map(|e| e.tool)
        .collect();
    assert_eq!(unsynced, [Tool::Codex]);
    Ok(())
}

struct NoInstaller;

impl ServiceInstaller for NoInstaller {
    fn install(
        &self,
        _platform: ServicePlatform,
        _spec: &ServiceSpec,
    ) -> Result<PathBuf, ServiceError> {
        Err(ServiceError::UnsupportedPlatform)
    }
}

// Covers: R-CFG-11
#[cfg(feature = "hub")]
#[test]
fn hub_refuses_to_start_on_invalid_config_and_leaves_file_untouched() -> TestResult {
    let dir = TempDir::new()?;
    let config = dir.path().join("config.json");
    let broken = "{\n  \"server\": { \"url\": \"http://0.0.0.0:7742\" ";
    std::fs::write(&config, broken)?;
    let output = Command::new(env!("CARGO_BIN_EXE_tokonomi"))
        .args(["hub", "serve", "--config"])
        .arg(&config)
        .arg("--db")
        .arg(dir.path().join("tokonomi.sqlite"))
        .output()?;
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(&config.display().to_string()), "{stderr}");
    let lower = stderr.to_ascii_lowercase();
    assert!(
        lower.contains("line 2") && lower.contains("column"),
        "{stderr}"
    );
    assert!(!stderr.contains("not yet implemented"), "{stderr}");
    assert_eq!(std::fs::read_to_string(&config)?, broken);
    Ok(())
}
