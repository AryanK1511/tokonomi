#[path = "contracts/dashboard.rs"]
mod dashboard;

use std::error::Error;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use http_body_util::BodyExt;
use proptest::prelude::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tokonomi_hub::{AuditWriter, HubState, SystemClock, router};
use tower::ServiceExt;

type TestResult = Result<(), Box<dyn Error>>;

fn default_config() -> Value {
    serde_json::from_str(&tokonomi_core::config::default_tokonomi_config_json())
        .unwrap_or(Value::Null)
}

fn default_policy() -> Value {
    let mut policy = default_config()["hub"]["logging"].clone();
    policy["tools"] = json!(tokonomi_integrations::registry::Registry::builtin().tools());
    policy
}

fn revision(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Value,
}

struct Hub {
    dir: TempDir,
    state: HubState,
}

impl Hub {
    fn with_file(content: Option<&str>) -> Result<Self, Box<dyn Error>> {
        let dir = TempDir::new()?;
        let config_path = dir.path().join("config.json");
        if let Some(text) = content {
            std::fs::write(&config_path, text)?;
        }
        let audit: AuditWriter = Arc::new(Mutex::new(Vec::<u8>::new()));
        let state = HubState::open(
            &dir.path().join("tokonomi.sqlite"),
            Arc::new(SystemClock),
            audit,
        )?
        .with_config(&config_path)?;
        Ok(Self { dir, state })
    }

    fn new() -> Result<Self, Box<dyn Error>> {
        Self::with_file(None)
    }

    fn with_config(config: &Value) -> Result<Self, Box<dyn Error>> {
        Self::with_file(Some(&serde_json::to_string_pretty(config)?))
    }

    fn config_path(&self) -> PathBuf {
        self.dir.path().join("config.json")
    }

    fn file_bytes(&self) -> Result<Vec<u8>, Box<dyn Error>> {
        Ok(std::fs::read(self.config_path())?)
    }

    fn file_json(&self) -> Result<Value, Box<dyn Error>> {
        Ok(serde_json::from_slice(&self.file_bytes()?)?)
    }

    fn file_revision(&self) -> Result<String, Box<dyn Error>> {
        Ok(revision(&self.file_bytes()?))
    }

    fn write_external(&self, text: &str) -> TestResult {
        std::fs::write(self.config_path(), text)?;
        Ok(())
    }

    fn usage_event_rows(&self) -> Result<i64, Box<dyn Error>> {
        let conn = rusqlite::Connection::open(self.dir.path().join("tokonomi.sqlite"))?;
        Ok(conn.query_row("SELECT COUNT(*) FROM usage_events", [], |r| r.get(0))?)
    }

    async fn send(
        &self,
        method: &str,
        uri: &str,
        headers: &[(&str, String)],
        body: Option<String>,
    ) -> Result<Reply, Box<dyn Error>> {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json");
        for (name, value) in headers {
            builder = builder.header(*name, value);
        }
        let request = builder.body(Body::from(body.unwrap_or_default()))?;
        let Ok(response) = router(self.state.clone())
            .oneshot(dashboard::authorize(&self.state, request).await?)
            .await;
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = response.into_body().collect().await?.to_bytes();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
        };
        Ok(Reply {
            status,
            headers,
            body,
        })
    }

    async fn get_config(&self) -> Result<Reply, Box<dyn Error>> {
        self.send("GET", "/api/v1/config", &[], None).await
    }

    async fn put_config(
        &self,
        if_match: Option<&str>,
        body: String,
    ) -> Result<Reply, Box<dyn Error>> {
        let headers: Vec<(&str, String)> = if_match
            .map(|rev| vec![("if-match", format!("\"{rev}\""))])
            .unwrap_or_default();
        self.send("PUT", "/api/v1/config", &headers, Some(body))
            .await
    }

    async fn create_token(&self, machine_id: Option<&str>) -> Result<Reply, Box<dyn Error>> {
        let body = match machine_id {
            Some(id) => json!({ "machine_id": id }).to_string(),
            None => "{}".to_owned(),
        };
        self.send("POST", "/api/v1/join-tokens", &[], Some(body))
            .await
    }

    async fn enroll(
        &self,
        machine_id: Option<&str>,
        hostname: &str,
    ) -> Result<Reply, Box<dyn Error>> {
        let token = self.create_token(machine_id).await?.body["join_token"]
            .as_str()
            .ok_or("missing join_token")?
            .to_owned();
        let body = json!({ "join_token": token, "hostname": hostname }).to_string();
        self.send("POST", "/api/v1/agent/enroll", &[], Some(body))
            .await
    }

    async fn enroll_new(&self, hostname: &str) -> Result<(String, String), Box<dyn Error>> {
        let reply = self.enroll(None, hostname).await?;
        assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
        Ok((
            reply.body["machine_id"]
                .as_str()
                .ok_or("machine_id")?
                .to_owned(),
            reply.body["machine_secret"]
                .as_str()
                .ok_or("machine_secret")?
                .to_owned(),
        ))
    }

    async fn agent_post(
        &self,
        path: &str,
        secret: &str,
        body: Value,
    ) -> Result<Reply, Box<dyn Error>> {
        self.send(
            "POST",
            path,
            &[("authorization", format!("Bearer {secret}"))],
            Some(body.to_string()),
        )
        .await
    }
}

fn usage_event(tool: &str, id_char: char) -> Value {
    json!({
        "event_id": id_char.to_string().repeat(64),
        "tool": tool,
        "model": "test-model",
        "session_id": "s1",
        "is_subagent": false,
        "subagent_id": null,
        "timestamp": "2026-12-09T12:00:00Z",
        "tokens": {
            "input_tokens": 10,
            "output_tokens": 5,
            "thinking_tokens": 0,
            "cache_read_tokens": 0,
            "cache_write_5m_tokens": 0,
            "cache_write_1h_tokens": 0
        }
    })
}

// Covers: R-CFG-10
#[tokio::test]
async fn missing_hub_config_is_initialized_with_defaults() -> TestResult {
    let hub = Hub::new()?;
    assert_eq!(hub.file_json()?, default_config());
    assert_eq!(hub.state.active_revision(), Some(hub.file_revision()?));
    let leftovers: Vec<_> = std::fs::read_dir(hub.dir.path())?
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains("config.json") && n != "config.json")
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    Ok(())
}

// Covers: R-CFG-12
#[tokio::test]
async fn get_config_returns_config_revision_null_error_and_etag() -> TestResult {
    let hub = Hub::new()?;
    let reply = hub.get_config().await?;
    assert_eq!(reply.status, StatusCode::OK);
    let rev = hub.file_revision()?;
    assert_eq!(reply.body["config"], default_config());
    assert_eq!(reply.body["revision"], json!(rev));
    assert_eq!(reply.body["error"], Value::Null);
    assert_eq!(
        reply.headers.get("etag").and_then(|v| v.to_str().ok()),
        Some(format!("\"{rev}\"").as_str())
    );
    Ok(())
}

// Covers: R-CFG-13
#[tokio::test]
async fn put_config_with_matching_if_match_writes_atomically_and_activates() -> TestResult {
    let hub = Hub::new()?;
    let rev = hub.file_revision()?;
    let mut next = default_config();
    next["reporting_time_zone"] = json!("America/Toronto");
    let reply = hub.put_config(Some(&rev), next.to_string()).await?;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(hub.file_json()?, next);
    assert_eq!(reply.body["revision"], json!(hub.file_revision()?));
    assert_ne!(reply.body["revision"], json!(rev));
    let get = hub.get_config().await?;
    assert_eq!(get.body["config"], next);
    assert_eq!(hub.state.active_revision(), Some(hub.file_revision()?));
    Ok(())
}

// Covers: R-CFG-14
#[tokio::test]
async fn put_config_without_if_match_returns_428() -> TestResult {
    let hub = Hub::new()?;
    let before = hub.file_bytes()?;
    let reply = hub.put_config(None, default_config().to_string()).await?;
    assert_eq!(reply.status, StatusCode::PRECONDITION_REQUIRED);
    assert_eq!(hub.file_bytes()?, before);
    Ok(())
}

// Covers: R-CFG-15
#[tokio::test]
async fn put_config_with_stale_revision_or_broken_file_returns_409() -> TestResult {
    let hub = Hub::new()?;
    let stale = hub.file_revision()?;
    let mut edited = default_config();
    edited["hub"]["logging"]["traces"] = json!(false);
    hub.write_external(&edited.to_string())?;
    let before = hub.file_bytes()?;
    let reply = hub
        .put_config(Some(&stale), default_config().to_string())
        .await?;
    assert_eq!(reply.status, StatusCode::CONFLICT);
    assert_eq!(hub.file_bytes()?, before);

    hub.write_external("{ \"server\": ")?;
    let broken_rev = hub.file_revision()?;
    let reply = hub
        .put_config(Some(&broken_rev), default_config().to_string())
        .await?;
    assert_eq!(reply.status, StatusCode::CONFLICT);
    assert_eq!(hub.file_bytes()?, b"{ \"server\": ");
    Ok(())
}

// Covers: R-CFG-16
#[tokio::test]
async fn put_config_with_invalid_body_returns_400_and_changes_nothing() -> TestResult {
    let hub = Hub::new()?;
    let before = hub.file_bytes()?;
    let rev = hub.file_revision()?;
    let mut bad_url = default_config();
    bad_url["hub"]["server"]["url"] = json!("http://0.0.0.0:7742");
    let mut bad_zone = default_config();
    bad_zone["reporting_time_zone"] = json!("Unknown/Invalid");
    let mut obsolete = default_config();
    obsolete["hub"]["logging"]["redaction"] = json!({"enabled":true});
    let mut unknown_key = default_config();
    unknown_key["hub"]["logging"]["trace"] = json!(false);
    for body in [
        "{not json".to_owned(),
        bad_url.to_string(),
        bad_zone.to_string(),
        obsolete.to_string(),
        unknown_key.to_string(),
    ] {
        let reply = hub.put_config(Some(&rev), body.clone()).await?;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            reply.body["error"].as_str().is_some_and(|e| !e.is_empty()),
            "{}",
            reply.body
        );
        assert_eq!(hub.file_bytes()?, before);
        assert_eq!(hub.get_config().await?.body["config"], default_config());
    }
    Ok(())
}

// Covers: R-CFG-17
#[tokio::test]
async fn external_valid_edit_is_applied_before_next_config_dependent_request() -> TestResult {
    let hub = Hub::new()?;
    let mut edited = default_config();
    edited["hub"]["logging"]["traces"] = json!(false);
    hub.write_external(&serde_json::to_string_pretty(&edited)?)?;
    let get = hub.get_config().await?;
    assert_eq!(get.body["config"], edited);
    assert_eq!(get.body["revision"], json!(hub.file_revision()?));

    edited["hub"]["logging"]["tools"] = json!(["codex"]);
    hub.write_external(&edited.to_string())?;
    let reply = hub.enroll(None, "laptop").await?;
    assert_eq!(reply.status, StatusCode::CREATED);
    assert_eq!(reply.body["collection_policy"]["traces"], json!(false));
    assert_eq!(reply.body["collection_policy"]["tools"], json!(["codex"]));
    Ok(())
}

// Covers: R-CFG-18
#[tokio::test]
async fn broken_external_edit_keeps_last_valid_config_and_reports_error() -> TestResult {
    let hub = Hub::new()?;
    let (_, secret) = hub.enroll_new("laptop").await?;
    let valid = hub.file_json()?;
    hub.write_external("{\"server\": {\"url\": 42}")?;
    let get = hub.get_config().await?;
    assert_eq!(get.status, StatusCode::OK);
    assert_eq!(get.body["config"], valid);
    assert!(
        get.body["error"].as_str().is_some_and(|e| !e.is_empty()),
        "{}",
        get.body
    );
    assert_eq!(hub.file_bytes()?, b"{\"server\": {\"url\": 42}");
    let beat = hub
        .agent_post("/api/v1/agent/heartbeat", &secret, json!({}))
        .await?;
    assert_eq!(beat.status, StatusCode::OK);
    assert_eq!(beat.body["collection_policy"], default_policy());
    Ok(())
}

// Covers: R-CFG-19
#[test]
fn watcher_reloads_changed_file_within_two_seconds_without_requests() -> TestResult {
    let hub = Hub::new()?;
    hub.state.watch_config();
    let mut edited = default_config();
    edited["hub"]["logging"]["traces"] = json!(false);
    hub.write_external(&edited.to_string())?;
    let expected = hub.file_revision()?;
    let deadline = Instant::now() + Duration::from_millis(2_500);
    while hub.state.active_revision().as_deref() != Some(expected.as_str()) {
        assert!(Instant::now() < deadline, "config not reloaded within 2 s");
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

// Covers: R-CFG-20
#[tokio::test]
async fn enrollment_adds_missing_machine_entry_and_keeps_existing_ones() -> TestResult {
    let mut initial = default_config();
    initial["reporting_time_zone"] = json!("America/Toronto");
    let hub = Hub::with_config(&initial)?;
    let (machine_id, _) = hub.enroll_new("laptop").await?;
    let mut expected = initial.clone();
    expected["hub"]["machines"] = json!({ machine_id.clone(): { "hostname": "laptop" } });
    assert_eq!(hub.file_json()?, expected);

    let rev = hub.file_revision()?;
    expected["hub"]["machines"][&machine_id] = json!({
        "hostname": "renamed",
        "logging": { "traces": false }
    });
    assert_eq!(
        hub.put_config(Some(&rev), expected.to_string())
            .await?
            .status,
        StatusCode::OK
    );
    let reply = hub.enroll(Some(&machine_id), "laptop-2").await?;
    assert_eq!(reply.status, StatusCode::CREATED);
    assert_eq!(hub.file_json()?, expected);
    Ok(())
}

// Covers: R-CFG-21
#[tokio::test]
async fn machine_entry_for_unknown_id_is_accepted_and_ignored() -> TestResult {
    let mut config = default_config();
    config["hub"]["machines"] = json!({
        "m_AAAAAAAAAAAAAAAAAAAAAA": { "hostname": "gone", "logging": { "traces": false } }
    });
    let hub = Hub::with_config(&config)?;
    let get = hub.get_config().await?;
    assert_eq!(get.body["config"], config);
    assert_eq!(get.body["error"], Value::Null);
    let rev = hub.file_revision()?;
    assert_eq!(
        hub.put_config(Some(&rev), config.to_string()).await?.status,
        StatusCode::OK
    );
    let reply = hub.enroll(None, "laptop").await?;
    assert_eq!(reply.body["collection_policy"], default_policy());
    Ok(())
}

// Covers: R-CFG-22
#[tokio::test]
async fn revocation_leaves_machine_entry_unchanged() -> TestResult {
    let hub = Hub::new()?;
    let (machine_id, _) = hub.enroll_new("laptop").await?;
    let before = hub.file_bytes()?;
    let reply = hub
        .send(
            "DELETE",
            &format!("/api/v1/machines/{machine_id}"),
            &[],
            None,
        )
        .await?;
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    assert_eq!(hub.file_bytes()?, before);
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(8))]
    // Covers: R-CFG-23
    #[test]
    fn hub_config_never_contains_join_tokens_or_machine_secrets(
        hostnames in proptest::collection::vec("[a-z0-9-]{1,24}", 1..4),
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        let hub = Hub::new().map_err(|e| TestCaseError::fail(e.to_string()))?;
        let mut issued = Vec::new();
        for hostname in &hostnames {
            let (id, secret) = runtime
                .block_on(hub.enroll_new(hostname))
                .map_err(|e| TestCaseError::fail(e.to_string()))?;
            let token = runtime
                .block_on(hub.create_token(Some(&id)))
                .map_err(|e| TestCaseError::fail(e.to_string()))?
                .body["join_token"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            issued.push(secret);
            issued.push(token);
        }
        let text = String::from_utf8(hub.file_bytes().map_err(|e| TestCaseError::fail(e.to_string()))?)
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        prop_assert!(!text.contains("tkj_") && !text.contains("tks_"), "{}", text);
        for value in &issued {
            prop_assert!(!text.contains(value.as_str()));
        }
    }
}

// Covers: R-CFG-25
#[tokio::test]
async fn enrollment_response_includes_resolved_collection_policy() -> TestResult {
    let hub = Hub::new()?;
    let reply = hub.enroll(None, "laptop").await?;
    assert_eq!(reply.status, StatusCode::CREATED);
    assert_eq!(reply.body["collection_policy"], default_policy());
    let machine_id = reply.body["machine_id"]
        .as_str()
        .ok_or("machine_id")?
        .to_owned();

    let mut config = hub.file_json()?;
    config["hub"]["machines"][&machine_id]["logging"] = json!({ "tools": ["codex"] });
    let rev = hub.file_revision()?;
    hub.put_config(Some(&rev), config.to_string()).await?;
    let reply = hub.enroll(Some(&machine_id), "laptop").await?;
    let mut expected = default_policy();
    expected["tools"] = json!(["codex"]);
    assert_eq!(reply.body["collection_policy"], expected);
    Ok(())
}

// Covers: R-CFG-26
#[tokio::test]
async fn ingest_response_includes_collection_policy() -> TestResult {
    let hub = Hub::new()?;
    let (_, secret) = hub.enroll_new("laptop").await?;
    let reply = hub
        .agent_post("/api/v1/agent/ingest", &secret, json!({ "events": [] }))
        .await?;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body["collection_policy"], default_policy());
    Ok(())
}

// Covers: R-CFG-27
#[tokio::test]
async fn ingest_discards_events_from_disabled_tools_with_200() -> TestResult {
    let mut config = default_config();
    config["hub"]["logging"]["tools"] = json!(["claude_code"]);
    let hub = Hub::with_config(&config)?;
    let (_, secret) = hub.enroll_new("laptop").await?;
    let reply = hub
        .agent_post(
            "/api/v1/agent/ingest",
            &secret,
            json!({ "events": [usage_event("codex", 'a')] }),
        )
        .await?;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(
        reply.body["collection_policy"]["tools"],
        json!(["claude_code"])
    );
    assert_eq!(hub.usage_event_rows()?, 0);
    Ok(())
}

// Covers: R-CFG-28
#[tokio::test]
async fn trace_chunks_are_discarded_with_200_while_traces_off() -> TestResult {
    let mut config = default_config();
    config["hub"]["logging"]["traces"] = json!(false);
    let hub = Hub::with_config(&config)?;
    let (_, secret) = hub.enroll_new("laptop").await?;
    let encoded = tokonomi_core::trace::encode_chunk(b"{\"type\":\"user\"}\n")?;
    let req = Request::builder()
        .method("POST")
        .uri("/api/v1/agent/traces/chunks")
        .header("authorization", format!("Bearer {secret}"))
        .header("content-type", "application/zstd")
        .header("x-tokonomi-tool", "claude_code")
        .header("x-tokonomi-session-id", "s1")
        .header("x-tokonomi-source-hash", "a".repeat(64))
        .header("x-tokonomi-seq", "0")
        .header("x-tokonomi-sha256", &encoded.sha256)
        .body(Body::from(encoded.compressed))?;
    let Ok(resp) = router(hub.state.clone()).oneshot(req).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await?.to_bytes();
    let body: Value = serde_json::from_slice(&bytes)?;
    assert_eq!(body["collection_policy"]["traces"], json!(false));
    assert!(hub.state.store().list_trace_chunks(None)?.is_empty());
    Ok(())
}

// Covers: R-CFG-29
#[tokio::test]
async fn policy_change_leaves_stored_usage_events_in_place() -> TestResult {
    let hub = Hub::new()?;
    let (_, secret) = hub.enroll_new("laptop").await?;
    let reply = hub
        .agent_post(
            "/api/v1/agent/ingest",
            &secret,
            json!({ "events": [usage_event("codex", 'b')] }),
        )
        .await?;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(hub.usage_event_rows()?, 1);
    let mut config = hub.file_json()?;
    config["hub"]["logging"]["tools"] = json!(["claude_code"]);
    let rev = hub.file_revision()?;
    assert_eq!(
        hub.put_config(Some(&rev), config.to_string()).await?.status,
        StatusCode::OK
    );
    assert_eq!(hub.usage_event_rows()?, 1);
    Ok(())
}

// Covers: R-CFG-33
#[tokio::test]
async fn join_token_response_includes_join_command_with_server_url() -> TestResult {
    let hub = Hub::new()?;
    let reply = hub.create_token(None).await?;
    let token = reply.body["join_token"].as_str().ok_or("join_token")?;
    assert_eq!(
        reply.body["join_command"],
        json!(format!(
            "tokonomi agent enroll http://127.0.0.1:7742 {token}"
        ))
    );

    let mut config = default_config();
    config["hub"]["server"]["url"] = json!("https://hub.example.ts.net");
    let rev = hub.file_revision()?;
    hub.put_config(Some(&rev), config.to_string()).await?;
    let reply = hub.create_token(None).await?;
    let token = reply.body["join_token"].as_str().ok_or("join_token")?;
    assert_eq!(
        reply.body["join_command"],
        json!(format!(
            "tokonomi agent enroll https://hub.example.ts.net {token}"
        ))
    );
    Ok(())
}
