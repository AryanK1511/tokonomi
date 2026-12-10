use std::collections::VecDeque;
use std::error::Error;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};

use serde_json::json;
use tempfile::TempDir;
use tokonomi_cli::agent_auth::{AgentEndpoint, Credentials, HubClient, HubResponse, HubTransport};
use tokonomi_cli::config::{SourcesConfig, filter_sources_by_policy};
use tokonomi_core::config::{CollectionPolicy, RedactionPolicy};
use tokonomi_core::model::Tool;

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
            "exclude_trace_projects": [],
            "redaction": { "enabled": true, "extra_patterns": [] }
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
fn agent_excludes_disabled_tool_sources_from_scanning() {
    let sources = SourcesConfig {
        claude_projects_dir: Some(PathBuf::from("/c")),
        codex_sessions_dir: Some(PathBuf::from("/x")),
        antigravity_dirs: vec![PathBuf::from("/a1"), PathBuf::from("/a2")],
    };
    let policy = CollectionPolicy {
        traces: true,
        tools: vec![Tool::ClaudeCode],
        exclude_projects: vec![],
        exclude_trace_projects: vec![],
        redaction: RedactionPolicy {
            enabled: true,
            extra_patterns: vec![],
        },
    };
    assert_eq!(
        filter_sources_by_policy(&sources, &policy),
        SourcesConfig {
            claude_projects_dir: Some(PathBuf::from("/c")),
            codex_sessions_dir: None,
            antigravity_dirs: vec![],
        }
    );
    let all = CollectionPolicy {
        tools: vec![Tool::ClaudeCode, Tool::Codex, Tool::Antigravity],
        ..policy
    };
    assert_eq!(filter_sources_by_policy(&sources, &all), sources);
}

// Covers: R-CFG-11
#[test]
fn hub_refuses_to_start_on_invalid_config_and_leaves_file_untouched() -> TestResult {
    let dir = TempDir::new()?;
    let config = dir.path().join("hub.json");
    let broken = "{\n  \"server\": { \"url\": \"http://0.0.0.0:7742\" ";
    std::fs::write(&config, broken)?;
    let output = Command::new(env!("CARGO_BIN_EXE_tokonomi"))
        .args(["hub", "serve", "--config"])
        .arg(&config)
        .arg("--db")
        .arg(dir.path().join("hub.sqlite"))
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
