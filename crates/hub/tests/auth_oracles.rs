use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use proptest::prelude::*;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokonomi_hub::{AuditWriter, Clock, HubError, HubState, router};
use tower::ServiceExt;

type TestResult = Result<(), Box<dyn Error>>;

const T0: i64 = 1_800_000_000_000_000;
const TTL_US: i64 = 900_000_000;
const AGENT_BEARER_ROUTES: [&str; 3] = [
    "/api/v1/agent/ingest",
    "/api/v1/agent/traces/chunks",
    "/api/v1/agent/heartbeat",
];

#[derive(Debug)]
struct ManualClock(AtomicI64);

impl Clock for ManualClock {
    fn now_us(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

struct Harness {
    dir: TempDir,
    clock: Arc<ManualClock>,
    audit: Arc<Mutex<Vec<u8>>>,
    state: HubState,
}

impl Harness {
    fn new() -> Result<Self, Box<dyn Error>> {
        let dir = TempDir::new()?;
        let clock = Arc::new(ManualClock(AtomicI64::new(T0)));
        let audit = Arc::new(Mutex::new(Vec::new()));
        let audit_writer: AuditWriter = audit.clone();
        let state = HubState::open(
            &dir.path().join("tokonomi.sqlite"),
            clock.clone(),
            audit_writer,
        )?;
        Ok(Self {
            dir,
            clock,
            audit,
            state,
        })
    }

    fn db_path(&self) -> PathBuf {
        self.dir.path().join("tokonomi.sqlite")
    }

    fn advance(&self, us: i64) {
        self.clock.0.fetch_add(us, Ordering::SeqCst);
    }

    fn audit_lines(&self) -> Result<Vec<Value>, Box<dyn Error>> {
        let bytes = self.audit.lock().map_err(|e| e.to_string())?.clone();
        let text = String::from_utf8(bytes)?;
        let mut lines = Vec::new();
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            lines.push(serde_json::from_str(line)?);
        }
        Ok(lines)
    }

    fn audit_text(&self) -> Result<String, Box<dyn Error>> {
        let bytes = self.audit.lock().map_err(|e| e.to_string())?.clone();
        Ok(String::from_utf8(bytes)?)
    }

    async fn call(
        &self,
        method: &str,
        uri: &str,
        bearer: Option<&str>,
        body: Option<&str>,
    ) -> Result<(StatusCode, Value), String> {
        send(
            &self.state,
            method,
            uri,
            bearer.map(|b| format!("Bearer {b}")),
            body,
        )
        .await
    }

    async fn create_token(&self, machine_id: Option<&str>) -> Result<String, Box<dyn Error>> {
        let body = match machine_id {
            Some(id) => json!({ "machine_id": id }).to_string(),
            None => "{}".to_owned(),
        };
        let (status, value) = self
            .call("POST", "/api/v1/join-tokens", None, Some(&body))
            .await?;
        assert!(status.is_success(), "join token creation failed: {status}");
        Ok(value["join_token"]
            .as_str()
            .ok_or("missing join_token")?
            .to_owned())
    }

    async fn enroll(&self, token: &str, hostname: &str) -> Result<(StatusCode, Value), String> {
        let body = json!({ "join_token": token, "hostname": hostname }).to_string();
        self.call("POST", "/api/v1/agent/enroll", None, Some(&body))
            .await
    }

    async fn enroll_new(&self) -> Result<(String, String), Box<dyn Error>> {
        let token = self.create_token(None).await?;
        let (status, value) = self.enroll(&token, "laptop").await?;
        assert_eq!(status, StatusCode::CREATED);
        Ok((
            value["machine_id"]
                .as_str()
                .ok_or("missing machine_id")?
                .to_owned(),
            value["machine_secret"]
                .as_str()
                .ok_or("missing machine_secret")?
                .to_owned(),
        ))
    }

    async fn heartbeat(&self, secret: &str) -> Result<StatusCode, String> {
        Ok(self
            .call("POST", "/api/v1/agent/heartbeat", Some(secret), Some("{}"))
            .await?
            .0)
    }

    fn revoked_at(&self, machine_id: &str) -> Result<Option<i64>, Box<dyn Error>> {
        let conn = rusqlite::Connection::open(self.db_path())?;
        Ok(conn.query_row(
            "SELECT revoked_at_us FROM machines WHERE machine_id = ?1",
            [machine_id],
            |row| row.get(0),
        )?)
    }
}

async fn send(
    state: &HubState,
    method: &str,
    uri: &str,
    authorization: Option<String>,
    body: Option<&str>,
) -> Result<(StatusCode, Value), String> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json");
    if let Some(auth) = authorization {
        builder = builder.header("authorization", auth);
    }
    let request = builder
        .body(Body::from(body.unwrap_or("").to_owned()))
        .map_err(|e| e.to_string())?;
    let Ok(response) = router(state.clone()).oneshot(request).await;
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .map_err(|e| e.to_string())?
        .to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or(Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    };
    Ok((status, value))
}

fn is_base64url(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn assert_secret_format(value: &str, prefix: &str, body_len: usize) {
    assert!(value.starts_with(prefix), "{value:?} lacks prefix {prefix}");
    let rest = &value[prefix.len()..];
    assert_eq!(rest.len(), body_len, "{value:?} has wrong length");
    assert!(is_base64url(rest), "{value:?} is not base64url");
}

fn unknown_secret() -> String {
    format!("tks_{}", "A".repeat(43))
}

fn read_store_bytes(db: &Path) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut all = Vec::new();
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let path = PathBuf::from(format!("{}{suffix}", db.display()));
        if path.exists() {
            all.extend(std::fs::read(path)?);
        }
    }
    Ok(all)
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}

// Covers: R-AUTH-1
#[tokio::test]
async fn join_token_creation_returns_tkj_token_expiring_in_15_minutes() -> TestResult {
    let hub = Harness::new()?;
    let (status, value) = hub
        .call("POST", "/api/v1/join-tokens", None, Some("{}"))
        .await?;
    assert!(status.is_success());
    let token = value["join_token"].as_str().ok_or("missing join_token")?;
    assert_secret_format(token, "tkj_", 43);
    assert_eq!(value["expires_at_us"].as_i64(), Some(T0 + TTL_US));

    let issued = hub.state.create_join_token(None)?;
    assert_secret_format(&issued.join_token, "tkj_", 43);
    assert_eq!(issued.expires_at_us, T0 + TTL_US);
    assert_eq!(issued.machine_id, None);
    assert_ne!(issued.join_token, token);
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(16))]
    // Covers: R-AUTH-1
    #[test]
    fn join_tokens_are_unique_and_expire_exactly_ttl_after_creation(
        start in 0i64..4_000_000_000_000_000,
        count in 2usize..8,
    ) {
        let hub = Harness::new().map_err(|e| TestCaseError::fail(e.to_string()))?;
        hub.clock.0.store(start, Ordering::SeqCst);
        let mut seen = std::collections::HashSet::new();
        for _ in 0..count {
            let issued = hub.state.create_join_token(None).map_err(|e| TestCaseError::fail(e.to_string()))?;
            prop_assert_eq!(issued.expires_at_us, start + TTL_US);
            prop_assert!(seen.insert(issued.join_token));
        }
    }
}

// Covers: R-AUTH-2
#[tokio::test]
async fn hub_store_never_contains_plaintext_join_tokens_or_machine_secrets() -> TestResult {
    let hub = Harness::new()?;
    let consumed = hub.create_token(None).await?;
    let (status, value) = hub.enroll(&consumed, "laptop").await?;
    assert_eq!(status, StatusCode::CREATED);
    let secret = value["machine_secret"]
        .as_str()
        .ok_or("missing machine_secret")?
        .to_owned();
    let pending = hub.create_token(None).await?;

    let bytes = read_store_bytes(&hub.db_path())?;
    assert!(!bytes.is_empty());
    for plaintext in [&consumed, &pending, &secret] {
        assert!(
            !contains(&bytes, plaintext),
            "hub store contains plaintext {plaintext}"
        );
        assert!(
            !contains(&bytes, &plaintext[4..]),
            "hub store contains plaintext body of {plaintext}"
        );
    }
    Ok(())
}

// Covers: R-AUTH-3
#[tokio::test]
async fn targeted_join_token_requires_existing_machine_but_allows_revoked() -> TestResult {
    let hub = Harness::new()?;
    let body = json!({ "machine_id": "m_AAAAAAAAAAAAAAAAAAAAAA" }).to_string();
    let (status, value) = hub
        .call("POST", "/api/v1/join-tokens", None, Some(&body))
        .await?;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(!value.to_string().contains("tkj_"));
    assert!(matches!(
        hub.state
            .create_join_token(Some("m_AAAAAAAAAAAAAAAAAAAAAA")),
        Err(HubError::MachineNotFound(_))
    ));

    let (machine_id, _) = hub.enroll_new().await?;
    hub.state.revoke_machine(&machine_id)?;
    let issued = hub.state.create_join_token(Some(&machine_id))?;
    assert_eq!(issued.machine_id.as_deref(), Some(machine_id.as_str()));
    let body = json!({ "machine_id": machine_id }).to_string();
    let (status, _) = hub
        .call("POST", "/api/v1/join-tokens", None, Some(&body))
        .await?;
    assert!(status.is_success());
    Ok(())
}

// Covers: R-AUTH-4
#[tokio::test]
async fn enroll_with_untargeted_token_creates_machine_and_returns_secret() -> TestResult {
    let hub = Harness::new()?;
    let token = hub.create_token(None).await?;
    let (status, value) = hub.enroll(&token, "work-laptop").await?;
    assert_eq!(status, StatusCode::CREATED);
    let machine_id = value["machine_id"].as_str().ok_or("missing machine_id")?;
    let secret = value["machine_secret"]
        .as_str()
        .ok_or("missing machine_secret")?;
    assert_secret_format(machine_id, "m_", 22);
    assert_secret_format(secret, "tks_", 43);
    assert_eq!(hub.heartbeat(secret).await?, StatusCode::OK);

    let conn = rusqlite::Connection::open(hub.db_path())?;
    let hostname: String = conn.query_row(
        "SELECT hostname FROM machines WHERE machine_id = ?1",
        [machine_id],
        |row| row.get(0),
    )?;
    assert_eq!(hostname, "work-laptop");

    let (_, second) = hub.enroll_new().await?;
    assert_ne!(second, secret);
    Ok(())
}

// Covers: R-AUTH-5
#[tokio::test]
async fn enroll_rejects_missing_malformed_unknown_expired_and_reused_tokens() -> TestResult {
    let hub = Harness::new()?;
    let (machine_id, secret) = hub.enroll_new().await?;

    let unknown = format!("tkj_{}", "B".repeat(43));
    for token in ["", "abc", "tks_notajointoken", unknown.as_str()] {
        assert_eq!(
            hub.enroll(token, "laptop").await?.0,
            StatusCode::UNAUTHORIZED,
            "token {token:?}"
        );
    }
    let (status, _) = hub
        .call(
            "POST",
            "/api/v1/agent/enroll",
            None,
            Some(r#"{"hostname":"laptop"}"#),
        )
        .await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let used = hub.create_token(None).await?;
    assert_eq!(hub.enroll(&used, "laptop").await?.0, StatusCode::CREATED);
    assert_eq!(
        hub.enroll(&used, "laptop").await?.0,
        StatusCode::UNAUTHORIZED
    );

    let targeted_expired = hub.create_token(Some(&machine_id)).await?;
    hub.advance(TTL_US + 1);
    let (status, value) = hub.enroll(&targeted_expired, "laptop").await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(!value.to_string().contains("tks_"));
    assert_eq!(hub.heartbeat(&secret).await?, StatusCode::OK);
    assert_eq!(hub.revoked_at(&machine_id)?, None);
    Ok(())
}

// Covers: R-AUTH-6
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_enrolls_with_one_token_yield_exactly_one_success() -> TestResult {
    let hub = Harness::new()?;
    let token = hub.create_token(None).await?;
    let body = json!({ "join_token": token, "hostname": "laptop" }).to_string();
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let state = hub.state.clone();
        let body = body.clone();
        tasks.push(tokio::spawn(async move {
            send(&state, "POST", "/api/v1/agent/enroll", None, Some(&body))
                .await
                .map(|r| r.0)
        }));
    }
    let mut statuses = Vec::new();
    for task in tasks {
        statuses.push(task.await??);
    }
    assert_eq!(
        statuses
            .iter()
            .filter(|s| **s == StatusCode::CREATED)
            .count(),
        1,
        "{statuses:?}"
    );
    assert_eq!(
        statuses
            .iter()
            .filter(|s| **s == StatusCode::UNAUTHORIZED)
            .count(),
        7,
        "{statuses:?}"
    );
    Ok(())
}

// Covers: R-AUTH-7
#[tokio::test]
async fn invalid_hostname_returns_400_and_leaves_token_unconsumed() -> TestResult {
    let hub = Harness::new()?;
    let token = hub.create_token(None).await?;
    assert_eq!(hub.enroll(&token, "").await?.0, StatusCode::BAD_REQUEST);
    assert_eq!(
        hub.enroll(&token, &"h".repeat(256)).await?.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        hub.enroll(&token, &"h".repeat(255)).await?.0,
        StatusCode::CREATED
    );

    let unknown = format!("tkj_{}", "C".repeat(43));
    assert_eq!(hub.enroll(&unknown, "").await?.0, StatusCode::UNAUTHORIZED);
    Ok(())
}

// Covers: R-AUTH-8
#[tokio::test]
async fn targeted_enroll_rotates_secret_and_clears_revocation() -> TestResult {
    let hub = Harness::new()?;
    let (machine_id, first) = hub.enroll_new().await?;

    let rotate = hub.create_token(Some(&machine_id)).await?;
    let (status, value) = hub.enroll(&rotate, "laptop").await?;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(value["machine_id"].as_str(), Some(machine_id.as_str()));
    let second = value["machine_secret"]
        .as_str()
        .ok_or("missing machine_secret")?
        .to_owned();
    assert_secret_format(&second, "tks_", 43);
    assert_ne!(second, first);
    assert_eq!(hub.heartbeat(&first).await?, StatusCode::UNAUTHORIZED);
    assert_eq!(hub.heartbeat(&second).await?, StatusCode::OK);

    hub.state.revoke_machine(&machine_id)?;
    assert_eq!(hub.heartbeat(&second).await?, StatusCode::UNAUTHORIZED);
    let reenroll = hub.create_token(Some(&machine_id)).await?;
    let (status, value) = hub.enroll(&reenroll, "laptop").await?;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(value["machine_id"].as_str(), Some(machine_id.as_str()));
    let third = value["machine_secret"]
        .as_str()
        .ok_or("missing machine_secret")?;
    assert_eq!(hub.revoked_at(&machine_id)?, None);
    assert_eq!(hub.heartbeat(third).await?, StatusCode::OK);
    assert_eq!(hub.heartbeat(&second).await?, StatusCode::UNAUTHORIZED);
    Ok(())
}

// Covers: R-AUTH-9
#[tokio::test]
async fn revocation_leaves_targeted_join_tokens_valid_until_expiry() -> TestResult {
    let hub = Harness::new()?;
    let (machine_id, _) = hub.enroll_new().await?;
    let pending = hub.create_token(Some(&machine_id)).await?;
    let expiring = hub.create_token(Some(&machine_id)).await?;
    let (status, _) = hub
        .call(
            "DELETE",
            &format!("/api/v1/machines/{machine_id}"),
            None,
            None,
        )
        .await?;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, value) = hub.enroll(&pending, "laptop").await?;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(value["machine_id"].as_str(), Some(machine_id.as_str()));

    hub.advance(TTL_US + 1);
    assert_eq!(
        hub.enroll(&expiring, "laptop").await?.0,
        StatusCode::UNAUTHORIZED
    );
    Ok(())
}

// Covers: R-AUTH-10
#[tokio::test]
async fn agent_routes_reject_missing_unknown_and_revoked_secrets_before_body() -> TestResult {
    let hub = Harness::new()?;
    let (machine_id, revoked) = hub.enroll_new().await?;
    hub.state.revoke_machine(&machine_id)?;
    let unknown = unknown_secret();

    for route in AGENT_BEARER_ROUTES {
        let cases: [Option<String>; 6] = [
            None,
            Some("Bearer".to_owned()),
            Some("Basic dXNlcjpwYXNz".to_owned()),
            Some("Bearer not-a-secret".to_owned()),
            Some(format!("Bearer {unknown}")),
            Some(format!("Bearer {revoked}")),
        ];
        for auth in cases {
            let (status, _) =
                send(&hub.state, "POST", route, auth.clone(), Some("not json {")).await?;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{route} with {auth:?}");
        }
    }
    Ok(())
}

// Covers: R-AUTH-11
#[tokio::test]
async fn heartbeat_with_valid_secret_returns_200_with_collection_policy() -> TestResult {
    let hub = Harness::new()?;
    let (_, secret) = hub.enroll_new().await?;
    let (_, other) = hub.enroll_new().await?;
    for presented in [&secret, &other] {
        let (status, body) = hub
            .call(
                "POST",
                "/api/v1/agent/heartbeat",
                Some(presented),
                Some("{}"),
            )
            .await?;
        assert_eq!(status, StatusCode::OK);
        assert!(body["collection_policy"].is_object(), "{body}");
    }
    for route in ["/api/v1/agent/ingest", "/api/v1/agent/traces/chunks"] {
        let (status, _) = hub.call("POST", route, Some(&secret), Some("{}")).await?;
        assert_ne!(status, StatusCode::UNAUTHORIZED, "{route}");
    }
    Ok(())
}

fn collect_rs(dir: &Path, out: &mut String) -> Result<(), Box<dyn Error>> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            collect_rs(&path, out)?;
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push_str(&std::fs::read_to_string(path)?);
        }
    }
    Ok(())
}

// Covers: R-AUTH-12
#[test]
fn hub_source_compares_secret_digests_in_constant_time() -> TestResult {
    let mut src = String::new();
    collect_rs(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut src)?;
    assert!(
        src.contains("ct_eq"),
        "hub source must compare Machine Secret digests with subtle::ConstantTimeEq::ct_eq"
    );
    Ok(())
}

// Covers: R-AUTH-13
#[tokio::test]
async fn admin_routes_live_outside_agent_prefix_and_agent_routes_require_credentials() -> TestResult
{
    let hub = Harness::new()?;
    let (machine_id, secret) = hub.enroll_new().await?;

    let (status, value) = hub
        .call("POST", "/api/v1/agent/join-tokens", None, Some("{}"))
        .await?;
    assert!(
        !status.is_success(),
        "join tokens must not be minted under /api/v1/agent/"
    );
    assert!(!value.to_string().contains("tkj_"));
    let (status, _) = hub
        .call(
            "DELETE",
            &format!("/api/v1/agent/machines/{machine_id}"),
            None,
            None,
        )
        .await?;
    assert!(!status.is_success());
    assert_eq!(hub.heartbeat(&secret).await?, StatusCode::OK);

    for route in ["/api/v1/agent/enroll"]
        .into_iter()
        .chain(AGENT_BEARER_ROUTES)
    {
        let (status, _) = hub.call("POST", route, None, Some("{}")).await?;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{route}");
    }
    Ok(())
}

// Covers: R-AUTH-14
#[tokio::test]
async fn revoke_sets_timestamp_once_keeps_row_and_blocks_secret() -> TestResult {
    let hub = Harness::new()?;
    let (machine_id, secret) = hub.enroll_new().await?;
    let (_, other_secret) = hub.enroll_new().await?;

    hub.advance(5_000_000);
    let revoke_uri = format!("/api/v1/machines/{machine_id}");
    let (status, _) = hub.call("DELETE", &revoke_uri, None, None).await?;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let revoked_at = T0 + 5_000_000;
    assert_eq!(hub.revoked_at(&machine_id)?, Some(revoked_at));
    assert_eq!(hub.heartbeat(&secret).await?, StatusCode::UNAUTHORIZED);
    assert_eq!(hub.heartbeat(&other_secret).await?, StatusCode::OK);

    hub.advance(5_000_000);
    let (status, _) = hub.call("DELETE", &revoke_uri, None, None).await?;
    assert_eq!(status, StatusCode::NO_CONTENT);
    hub.state.revoke_machine(&machine_id)?;
    assert_eq!(hub.revoked_at(&machine_id)?, Some(revoked_at));

    let conn = rusqlite::Connection::open(hub.db_path())?;
    let rows: i64 = conn.query_row(
        "SELECT COUNT(*) FROM machines WHERE machine_id = ?1",
        [&machine_id],
        |row| row.get(0),
    )?;
    assert_eq!(rows, 1);
    Ok(())
}

// Covers: R-AUTH-15
#[tokio::test]
async fn revoking_unknown_machine_returns_404_and_changes_nothing() -> TestResult {
    let hub = Harness::new()?;
    let (machine_id, secret) = hub.enroll_new().await?;
    let (status, _) = hub
        .call(
            "DELETE",
            "/api/v1/machines/m_AAAAAAAAAAAAAAAAAAAAAA",
            None,
            None,
        )
        .await?;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(matches!(
        hub.state.revoke_machine("m_AAAAAAAAAAAAAAAAAAAAAA"),
        Err(HubError::MachineNotFound(_))
    ));
    assert_eq!(hub.revoked_at(&machine_id)?, None);
    assert_eq!(hub.heartbeat(&secret).await?, StatusCode::OK);
    Ok(())
}

// Covers: R-AUTH-16
#[tokio::test]
async fn audit_log_records_enroll_revoke_and_auth_failures_as_json_lines() -> TestResult {
    let hub = Harness::new()?;
    let (machine_id, secret) = hub.enroll_new().await?;
    let lines = hub.audit_lines()?;
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["event"], "enroll");
    assert_eq!(lines[0]["outcome"], "success");
    assert_eq!(lines[0]["machine_id"].as_str(), Some(machine_id.as_str()));
    assert_eq!(lines[0]["ts_us"].as_i64(), Some(T0));

    hub.advance(1);
    let unknown = format!("tkj_{}", "D".repeat(43));
    assert_eq!(
        hub.enroll(&unknown, "laptop").await?.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        hub.heartbeat(&unknown_secret()).await?,
        StatusCode::UNAUTHORIZED
    );
    let lines = hub.audit_lines()?;
    assert_eq!(lines.len(), 3, "{lines:?}");
    for line in &lines[1..] {
        assert_eq!(line["event"], "auth_failure");
        assert_eq!(line["outcome"], "unauthorized");
        assert!(line["machine_id"].is_null());
        assert_eq!(line["ts_us"].as_i64(), Some(T0 + 1));
    }

    hub.advance(1);
    hub.state.revoke_machine(&machine_id)?;
    assert_eq!(hub.heartbeat(&secret).await?, StatusCode::UNAUTHORIZED);
    let lines = hub.audit_lines()?;
    assert_eq!(lines.len(), 5, "{lines:?}");
    assert_eq!(lines[3]["event"], "revoke");
    assert_eq!(lines[3]["outcome"], "success");
    assert_eq!(lines[3]["machine_id"].as_str(), Some(machine_id.as_str()));
    assert_eq!(lines[3]["ts_us"].as_i64(), Some(T0 + 2));
    assert_eq!(lines[4]["event"], "auth_failure");
    assert_eq!(lines[4]["outcome"], "unauthorized");
    assert_eq!(lines[4]["machine_id"].as_str(), Some(machine_id.as_str()));
    Ok(())
}

// Covers: R-AUTH-17
#[tokio::test]
async fn audit_log_never_contains_issued_tokens_or_secrets() -> TestResult {
    let hub = Harness::new()?;
    let token = hub.create_token(None).await?;
    let (_, value) = hub.enroll(&token, "laptop").await?;
    let machine_id = value["machine_id"]
        .as_str()
        .ok_or("missing machine_id")?
        .to_owned();
    let secret = value["machine_secret"]
        .as_str()
        .ok_or("missing machine_secret")?
        .to_owned();
    assert_eq!(
        hub.enroll(&token, "laptop").await?.0,
        StatusCode::UNAUTHORIZED
    );
    hub.state.revoke_machine(&machine_id)?;
    assert_eq!(hub.heartbeat(&secret).await?, StatusCode::UNAUTHORIZED);

    let audit = hub.audit_text()?;
    assert!(!audit.is_empty());
    assert!(
        !audit.contains("tkj_") && !audit.contains("tks_"),
        "{audit}"
    );
    assert!(
        !audit.contains(&token[4..]) && !audit.contains(&secret[4..]),
        "{audit}"
    );
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(16))]
    // Covers: R-AUTH-17
    #[test]
    fn audit_log_never_echoes_presented_credentials(
        suffix in "[A-Za-z0-9_-]{1,64}",
        use_join_token in any::<bool>(),
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        let hub = Harness::new().map_err(|e| TestCaseError::fail(e.to_string()))?;
        let presented = if use_join_token { format!("tkj_{suffix}") } else { format!("tks_{suffix}") };
        let status = runtime
            .block_on(async {
                if use_join_token {
                    hub.enroll(&presented, "laptop").await.map(|r| r.0)
                } else {
                    hub.heartbeat(&presented).await
                }
            })
            .map_err(TestCaseError::fail)?;
        prop_assert_eq!(status, StatusCode::UNAUTHORIZED);
        let audit = hub.audit_text().map_err(|e| TestCaseError::fail(e.to_string()))?;
        prop_assert!(!audit.is_empty());
        prop_assert!(!audit.contains(&presented));
        prop_assert!(!audit.contains("tkj_") && !audit.contains("tks_"));
    }
}
