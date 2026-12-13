use std::collections::VecDeque;
use std::error::Error;
use std::path::Path;
use std::sync::{Arc, Mutex};

#[cfg(feature = "hub")]
use axum::body::Body;
#[cfg(feature = "hub")]
use axum::http::{Request, StatusCode};
use proptest::prelude::*;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokonomi_agent::auth::{
    AgentAuthError, AgentEndpoint, Credentials, EnrollOptions, HubClient, HubResponse,
    HubTransport, check_transport, default_credentials_path, enroll, load_credentials,
};
#[cfg(feature = "hub")]
use tokonomi_cli::cli::run_cli;
#[cfg(feature = "hub")]
use tokonomi_hub::{AuditWriter, HubState, SystemClock, router};
#[cfg(feature = "hub")]
use tower::ServiceExt;

type TestResult = Result<(), Box<dyn Error>>;

const SECRET: &str = "tks_SSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSS";
const JOIN: &str = "tkj_JJJJJJJJJJJJJJJJJJJJJJJJJJJJJJJJJJJJJJJJJJJ";
const MACHINE: &str = "m_MMMMMMMMMMMMMMMMMMMMMM";

#[derive(Clone, Debug)]
struct Call {
    url: String,
    bearer: Option<String>,
    body: String,
}

#[derive(Clone, Default)]
struct FakeTransport {
    calls: Arc<Mutex<Vec<Call>>>,
    responses: Arc<Mutex<VecDeque<Result<HubResponse, String>>>>,
}

impl FakeTransport {
    fn with(responses: Vec<Result<HubResponse, String>>) -> Self {
        Self {
            calls: Arc::default(),
            responses: Arc::new(Mutex::new(responses.into())),
        }
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.lock().map(|c| c.clone()).unwrap_or_default()
    }
}

impl HubTransport for FakeTransport {
    fn post(
        &self,
        url: &str,
        bearer: Option<&str>,
        json_body: &str,
    ) -> Result<HubResponse, String> {
        if let Ok(mut calls) = self.calls.lock() {
            calls.push(Call {
                url: url.to_owned(),
                bearer: bearer.map(str::to_owned),
                body: json_body.to_owned(),
            });
        }
        self.responses
            .lock()
            .map_err(|e| e.to_string())?
            .pop_front()
            .unwrap_or_else(|| Err("no scripted response".to_owned()))
    }
}

fn ok(status: u16, body: &str) -> Result<HubResponse, String> {
    Ok(HubResponse {
        status,
        body: body.to_owned(),
    })
}

fn enroll_ok() -> Result<HubResponse, String> {
    ok(
        201,
        &json!({ "machine_id": MACHINE, "machine_secret": SECRET }).to_string(),
    )
}

fn options<'a>(hub_url: &'a str, path: &'a Path, force: bool) -> EnrollOptions<'a> {
    EnrollOptions {
        hub_url,
        join_token: JOIN,
        hostname: "laptop",
        credentials_path: path,
        allow_insecure_http: false,
        force,
    }
}

fn policy_body() -> String {
    json!({
        "collection_policy": {
            "traces": true,
            "tools": ["claude_code", "codex", "antigravity"],
            "exclude_projects": [],
            "exclude_trace_projects": [],
            "redaction": { "enabled": true, "extra_patterns": [] }
        }
    })
    .to_string()
}

fn credentials(hub_url: &str) -> Credentials {
    Credentials {
        hub_url: hub_url.to_owned(),
        machine_id: MACHINE.to_owned(),
        machine_secret: SECRET.to_owned(),
    }
}

#[cfg(unix)]
fn mode(path: &Path) -> Result<u32, Box<dyn Error>> {
    use std::os::unix::fs::PermissionsExt;
    Ok(std::fs::metadata(path)?.permissions().mode() & 0o777)
}

#[cfg(unix)]
fn write_with_mode(path: &Path, contents: &str, mode: u32) -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, contents)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    Ok(())
}

// Covers: R-AUTH-18
#[test]
fn transport_guard_allows_https_and_exact_loopback_http_only() {
    let allowed = [
        "https://hub.example.com",
        "https://hub.example.com:8443/base",
        "https://100.64.0.1",
        "http://127.0.0.1:8080",
        "http://localhost",
        "http://localhost:3000/",
        "http://[::1]:8080",
    ];
    for url in allowed {
        assert!(
            check_transport(url, false).is_ok(),
            "{url} should be allowed"
        );
    }
    let rejected = [
        "http://hub.example.com",
        "http://100.64.0.1:8080",
        "http://localhost.evil.com",
        "http://127.0.0.1.nip.io",
        "http://localhost@evil.com",
        "http://evil.com/?h=localhost",
        "http://evil.com#localhost",
        "ftp://localhost",
        "hub.example.com",
        "",
    ];
    for url in rejected {
        assert!(
            matches!(
                check_transport(url, false),
                Err(AgentAuthError::InsecureTransport(_))
            ),
            "{url} should be rejected"
        );
    }
    assert!(check_transport("http://hub.example.com", true).is_ok());
}

// Covers: R-AUTH-18
#[test]
fn insecure_hub_url_sends_no_request_for_enroll_or_client() -> TestResult {
    let dir = TempDir::new()?;
    let path = dir.path().join("credentials.json");
    let transport = FakeTransport::with(vec![enroll_ok()]);
    let result = enroll(&transport, &options("http://hub.example.com", &path, false));
    assert!(matches!(result, Err(AgentAuthError::InsecureTransport(_))));
    assert!(transport.calls().is_empty());
    assert!(!path.exists());

    let mut opts = options("http://hub.example.com", &path, false);
    opts.allow_insecure_http = true;
    enroll(&transport, &opts)?;
    assert_eq!(transport.calls().len(), 1);

    let client_transport = FakeTransport::with(vec![ok(204, "")]);
    let client = HubClient::new(
        credentials("http://hub.example.com"),
        Box::new(client_transport.clone()),
        false,
    );
    assert!(matches!(client, Err(AgentAuthError::InsecureTransport(_))));
    assert!(client_transport.calls().is_empty());
    Ok(())
}

proptest! {
    // Covers: R-AUTH-18
    #[test]
    fn non_loopback_http_hosts_are_rejected_and_https_accepted(
        host in "[a-z][a-z0-9]{0,11}\\.(com|net|io|ts\\.net)",
        port in proptest::option::of(1u16..),
    ) {
        let authority = match port { Some(p) => format!("{host}:{p}"), None => host };
        let http_rejected = matches!(
            check_transport(&format!("http://{authority}"), false),
            Err(AgentAuthError::InsecureTransport(_))
        );
        prop_assert!(http_rejected);
        let https_url = format!("https://{authority}");
        let http_url = format!("http://{authority}");
        prop_assert!(check_transport(&https_url, false).is_ok());
        prop_assert!(check_transport(&http_url, true).is_ok());
    }
}

// Covers: R-AUTH-19
#[test]
fn successful_enroll_writes_0600_credentials_atomically() -> TestResult {
    let dir = TempDir::new()?;
    let path = dir.path().join("credentials.json");
    let transport = FakeTransport::with(vec![enroll_ok()]);
    let creds = enroll(
        &transport,
        &options("https://hub.example.com", &path, false),
    )?;
    assert_eq!(creds, credentials("https://hub.example.com"));

    let calls = transport.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].url, "https://hub.example.com/api/v1/agent/enroll");
    assert_eq!(calls[0].bearer, None);
    let body: Value = serde_json::from_str(&calls[0].body)?;
    assert_eq!(body["join_token"], JOIN);
    assert_eq!(body["hostname"], "laptop");

    let stored: Value = serde_json::from_str(&std::fs::read_to_string(&path)?)?;
    assert_eq!(
        stored,
        json!({ "hub_url": "https://hub.example.com", "machine_id": MACHINE, "machine_secret": SECRET })
    );
    #[cfg(unix)]
    assert_eq!(mode(&path)?, 0o600);
    let entries: Vec<_> = std::fs::read_dir(dir.path())?.collect::<Result<_, _>>()?;
    assert_eq!(entries.len(), 1, "temporary files left behind: {entries:?}");
    assert_eq!(load_credentials(&path)?, creds);

    let default = default_credentials_path();
    assert!(
        default.ends_with(".config/tokonomi/credentials.json"),
        "{default:?}"
    );
    Ok(())
}

// Covers: R-AUTH-20
#[test]
fn failed_enroll_leaves_credentials_absent_or_unchanged() -> TestResult {
    let dir = TempDir::new()?;
    let path = dir.path().join("credentials.json");
    let transport = FakeTransport::with(vec![
        ok(401, ""),
        Err("connection refused".to_owned()),
        ok(200, "{}"),
    ]);
    let opts = options("https://hub.example.com", &path, false);
    assert!(matches!(
        enroll(&transport, &opts),
        Err(AgentAuthError::EnrollRejected(401))
    ));
    assert!(!path.exists());
    assert!(matches!(
        enroll(&transport, &opts),
        Err(AgentAuthError::Transport(_))
    ));
    assert!(!path.exists());
    assert!(enroll(&transport, &opts).is_err());
    assert!(!path.exists());

    let original = r#"{"hub_url":"https://old","machine_id":"m_old","machine_secret":"tks_old"}"#;
    std::fs::write(&path, original)?;
    let transport = FakeTransport::with(vec![ok(500, "boom")]);
    let result = enroll(&transport, &options("https://hub.example.com", &path, true));
    assert!(matches!(result, Err(AgentAuthError::EnrollRejected(500))));
    assert_eq!(std::fs::read_to_string(&path)?, original);
    Ok(())
}

// Covers: R-AUTH-21
#[test]
fn enroll_refuses_to_overwrite_credentials_without_force() -> TestResult {
    let dir = TempDir::new()?;
    let path = dir.path().join("credentials.json");
    let original = r#"{"hub_url":"https://old","machine_id":"m_old","machine_secret":"tks_old"}"#;
    std::fs::write(&path, original)?;

    let transport = FakeTransport::with(vec![enroll_ok()]);
    let result = enroll(
        &transport,
        &options("https://hub.example.com", &path, false),
    );
    assert!(matches!(result, Err(AgentAuthError::CredentialsExist(_))));
    assert!(transport.calls().is_empty());
    assert_eq!(std::fs::read_to_string(&path)?, original);

    enroll(&transport, &options("https://hub.example.com", &path, true))?;
    assert_eq!(transport.calls().len(), 1);
    let stored: Value = serde_json::from_str(&std::fs::read_to_string(&path)?)?;
    assert_eq!(stored["machine_secret"], SECRET);
    Ok(())
}

// Covers: R-AUTH-22
#[cfg(unix)]
#[test]
fn credentials_with_group_or_other_bits_are_refused() -> TestResult {
    let dir = TempDir::new()?;
    let path = dir.path().join("credentials.json");
    let contents = serde_json::to_string(&credentials("https://hub.example.com"))?;
    for loose in [0o644, 0o640, 0o604, 0o660, 0o601] {
        write_with_mode(&path, &contents, loose)?;
        let err = load_credentials(&path);
        assert!(
            matches!(err, Err(AgentAuthError::InsecurePermissions(_))),
            "mode {loose:o}"
        );
        if let Err(e) = err {
            assert!(e.to_string().contains("chmod 600"), "{e}");
        }
    }
    write_with_mode(&path, &contents, 0o600)?;
    assert_eq!(
        load_credentials(&path)?,
        credentials("https://hub.example.com")
    );
    Ok(())
}

// Covers: R-AUTH-23
#[test]
fn hub_client_sends_bearer_secret_to_each_agent_endpoint() -> TestResult {
    let transport = FakeTransport::with(vec![
        ok(200, &policy_body()),
        ok(200, &policy_body()),
        ok(200, &policy_body()),
    ]);
    let mut client = HubClient::new(
        credentials("https://hub.example.com"),
        Box::new(transport.clone()),
        false,
    )?;
    client.post(AgentEndpoint::Heartbeat, "{}")?;
    client.post(AgentEndpoint::Ingest, "{}")?;
    client.post(AgentEndpoint::TraceChunks, "{}")?;

    let calls = transport.calls();
    let urls: Vec<_> = calls.iter().map(|c| c.url.as_str()).collect();
    assert_eq!(
        urls,
        [
            "https://hub.example.com/api/v1/agent/heartbeat",
            "https://hub.example.com/api/v1/agent/ingest",
            "https://hub.example.com/api/v1/agent/traces/chunks",
        ]
    );
    assert!(calls.iter().all(|c| c.bearer.as_deref() == Some(SECRET)));
    Ok(())
}

// Covers: R-AUTH-24
#[test]
fn hub_client_stops_after_401_and_asks_for_reenroll() -> TestResult {
    let transport = FakeTransport::with(vec![
        ok(200, &policy_body()),
        ok(401, ""),
        ok(200, &policy_body()),
        ok(200, &policy_body()),
    ]);
    let mut client = HubClient::new(
        credentials("https://hub.example.com"),
        Box::new(transport.clone()),
        false,
    )?;
    assert_eq!(client.post(AgentEndpoint::Heartbeat, "{}")?.status, 200);

    let err = client.post(AgentEndpoint::Ingest, "{}");
    assert!(matches!(err, Err(AgentAuthError::ReEnrollRequired)));
    if let Err(e) = err {
        assert!(e.to_string().contains("tokonomi agent enroll"), "{e}");
    }
    for endpoint in [
        AgentEndpoint::Heartbeat,
        AgentEndpoint::Ingest,
        AgentEndpoint::TraceChunks,
    ] {
        assert!(matches!(
            client.post(endpoint, "{}"),
            Err(AgentAuthError::ReEnrollRequired)
        ));
    }
    assert_eq!(transport.calls().len(), 2);
    Ok(())
}

#[cfg(feature = "hub")]
fn open_hub(db: &Path) -> Result<HubState, Box<dyn Error>> {
    let audit: AuditWriter = Arc::new(Mutex::new(Vec::<u8>::new()));
    Ok(HubState::open(db, Arc::new(SystemClock), audit)?)
}

#[cfg(feature = "hub")]
async fn post(
    state: &HubState,
    uri: &str,
    bearer: Option<&str>,
    body: Value,
) -> Result<(StatusCode, Value), Box<dyn Error>> {
    let mut builder = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/json");
    if let Some(b) = bearer {
        builder = builder.header("authorization", format!("Bearer {b}"));
    }
    let Ok(response) = router(state.clone())
        .oneshot(builder.body(Body::from(body.to_string()))?)
        .await;
    let status = response.status();
    let bytes = http_body_util::BodyExt::collect(response.into_body())
        .await?
        .to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)?
    };
    Ok((status, value))
}

#[cfg(feature = "hub")]
fn token_in(output: &str) -> Option<String> {
    output
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .find(|w| w.starts_with("tkj_"))
        .map(str::to_owned)
}

// Covers: R-AUTH-1
#[cfg(feature = "hub")]
#[tokio::test]
async fn hub_token_create_cli_prints_usable_join_token() -> TestResult {
    let dir = TempDir::new()?;
    let db = dir.path().join("tokonomi.sqlite");
    let db_arg = db.display().to_string();
    let cfg_arg = dir.path().join("config.json").display().to_string();
    let output = run_cli([
        "tokonomi", "hub", "token", "create", "--db", &db_arg, "--config", &cfg_arg,
    ])?;
    let token = token_in(&output).ok_or("no tkj_ token printed")?;
    assert_eq!(token.len(), 47);

    let state = open_hub(&db)?;
    let (status, _) = post(
        &state,
        "/api/v1/agent/enroll",
        None,
        json!({ "join_token": token, "hostname": "laptop" }),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);
    Ok(())
}

// Covers: R-AUTH-3, R-AUTH-14
#[cfg(feature = "hub")]
#[tokio::test]
async fn hub_cli_targets_and_revokes_existing_machines_only() -> TestResult {
    let dir = TempDir::new()?;
    let db = dir.path().join("tokonomi.sqlite");
    let db_arg = db.display().to_string();
    let cfg_arg = dir.path().join("config.json").display().to_string();
    let state = open_hub(&db)?;
    let token = state.create_join_token(None)?.join_token;
    let (status, value) = post(
        &state,
        "/api/v1/agent/enroll",
        None,
        json!({ "join_token": token, "hostname": "laptop" }),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);
    let machine_id = value["machine_id"]
        .as_str()
        .ok_or("missing machine_id")?
        .to_owned();
    let secret = value["machine_secret"]
        .as_str()
        .ok_or("missing machine_secret")?
        .to_owned();

    assert!(
        run_cli([
            "tokonomi",
            "hub",
            "token",
            "create",
            "--machine",
            "m_AAAAAAAAAAAAAAAAAAAAAA",
            "--db",
            &db_arg,
            "--config",
            &cfg_arg
        ])
        .is_err()
    );
    assert!(
        run_cli([
            "tokonomi",
            "hub",
            "machine",
            "revoke",
            "m_AAAAAAAAAAAAAAAAAAAAAA",
            "--db",
            &db_arg,
            "--config",
            &cfg_arg
        ])
        .is_err()
    );

    run_cli([
        "tokonomi",
        "hub",
        "machine",
        "revoke",
        machine_id.as_str(),
        "--db",
        &db_arg,
        "--config",
        &cfg_arg,
    ])?;
    let (status, _) = post(&state, "/api/v1/agent/heartbeat", Some(&secret), json!({})).await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let output = run_cli([
        "tokonomi",
        "hub",
        "token",
        "create",
        "--machine",
        machine_id.as_str(),
        "--db",
        &db_arg,
        "--config",
        &cfg_arg,
    ])?;
    let rotate = token_in(&output).ok_or("no tkj_ token printed")?;
    let (status, value) = post(
        &state,
        "/api/v1/agent/enroll",
        None,
        json!({ "join_token": rotate, "hostname": "laptop" }),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(value["machine_id"].as_str(), Some(machine_id.as_str()));
    Ok(())
}
