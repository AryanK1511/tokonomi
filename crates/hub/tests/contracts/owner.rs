use super::*;
use axum::extract::ConnectInfo;
use axum::http::header::{COOKIE, SET_COOKIE};
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use std::time::Duration;

type Check<T> = Result<T, Box<dyn Error>>;
const STATUS: &str = "/api/v1/auth/status";
const SETUP: &str = "/api/v1/auth/setup";
const LOGIN: &str = "/api/v1/auth/login";
const ACCOUNT: &str = "/api/v1/auth/account";
const SESSIONS: &str = "/api/v1/auth/sessions";
const LOGOUT: &str = "/api/v1/auth/logout";
const EMAIL: &str = "owner@example.test";
const PASSWORD: &str = "Unique 123";
const HOUR: i64 = 3_600_000_000;

fn credentials() -> Value {
    json!({"email":EMAIL,"password":PASSWORD})
}

fn setup(code: &str) -> Value {
    json!({"setup_code":code,"email":EMAIL,"password":PASSWORD,"name":"Owner"})
}

fn request(method: &str, path: &str, cookie: &str, body: Value) -> Check<Request<Body>> {
    let mut builder = Request::builder().method(method).uri(path)
        .extension(ConnectInfo(SocketAddr::from(([127,0,0,1], 7742))))
        .header("user-agent", "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 Chrome/130.0.0.0 Safari/537.36")
        .header("content-type","application/json");
    if method != "GET" {
        builder = builder.header("x-tokonomi-request", "1");
    }
    if !cookie.is_empty() {
        builder = builder.header(COOKIE, cookie);
    }
    Ok(builder.body(if body.is_null() {
        Body::empty()
    } else {
        Body::from(body.to_string())
    })?)
}

struct Reply {
    cookie: String,
    body: Value,
}

impl Reply {
    fn credential(&self) -> Check<&str> {
        let pair = self.cookie.split(';').next().ok_or("missing cookie")?;
        assert!(
            pair.split_once('=').is_some_and(|(_, v)| !v.is_empty()),
            "expected a session cookie"
        );
        Ok(pair)
    }
}

async fn check(app: &axum::Router, req: Request<Body>, status: u16) -> Check<Reply> {
    let path = req.uri().path().to_owned();
    let res = app.clone().oneshot(req).await?;
    assert_eq!(res.status(), status, "{path}");
    let cookie = res
        .headers()
        .get(SET_COOKIE)
        .map(|v| v.to_str())
        .transpose()?
        .unwrap_or_default()
        .to_owned();
    let bytes = res.into_body().collect().await?.to_bytes();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)?
    };
    Ok(Reply { cookie, body })
}

async fn get(app: &axum::Router, path: &str, cookie: &str) -> Check<Value> {
    Ok(check(app, request("GET", path, cookie, Value::Null)?, 200)
        .await?
        .body)
}

async fn create(h: &Harness, app: &axum::Router) -> Check<Reply> {
    let code = h.state.issue_setup_code()?;
    check(app, request("POST", SETUP, "", setup(&code))?, 201).await
}

async fn login(app: &axum::Router) -> Check<Reply> {
    check(app, request("POST", LOGIN, "", credentials())?, 200).await
}

async fn denied(app: &axum::Router, cookie: &str) -> TestResult {
    let res = app
        .clone()
        .oneshot(request("GET", ACCOUNT, cookie, Value::Null)?)
        .await?;
    assert_eq!(res.status(), 401);
    Ok(())
}

// Covers: R-ACCESS-1 R-ACCESS-2
#[tokio::test]
async fn anonymous_browser_gets_only_shell_and_setup_status() -> TestResult {
    let h = Harness::new()?;
    let app = router(h.state.clone());
    let shell = app
        .clone()
        .oneshot(request("GET", "/", "", Value::Null)?)
        .await?;
    assert_eq!(shell.status(), 200);
    assert_eq!(
        get(&app, STATUS, "").await?,
        json!({"status":"setup_required"})
    );
    let owner = create(&h, &app).await?;
    assert_eq!(get(&app, STATUS, "").await?, json!({"status":"signed_out"}));
    assert_eq!(
        get(&app, STATUS, owner.credential()?).await?,
        json!({"status":"signed_in"})
    );
    Ok(())
}

// Covers: R-ACCESS-2 R-ACCESS-3
#[tokio::test]
async fn private_routes_check_the_cookie_before_access_or_validation() -> TestResult {
    let h = Harness::new()?;
    let app = router(h.state.clone());
    let join = h.state.create_join_token(None)?.join_token;
    let (status, enrolled) = h.enroll(&join, "laptop").await?;
    assert_eq!(status, 201);
    let secret = enrolled["machine_secret"]
        .as_str()
        .ok_or("missing secret")?;
    assert_eq!(h.heartbeat(secret).await?, 200);
    let target = format!(
        "/api/v1/machines/{}",
        enrolled["machine_id"].as_str().ok_or("id")?
    );
    for (method, path) in [
        ("GET", "/api/v1/overview"),
        ("GET", "/api/v1/progress"),
        ("GET", "/api/v1/attribution"),
        ("GET", "/api/v1/machines"),
        ("GET", "/api/v1/sessions"),
        ("GET", "/api/v1/sessions/a/b"),
        ("GET", "/api/v1/traces/sessions/a/b"),
        ("GET", "/api/v1/config"),
        ("GET", "/api/v1/integrations"),
        ("GET", "/api/v1/integrations/codex"),
        ("GET", "/api/v1/stream"),
        ("GET", ACCOUNT),
        ("GET", SESSIONS),
        ("POST", "/api/v1/join-tokens"),
        ("DELETE", &target),
        ("PUT", "/api/v1/config"),
        ("PUT", "/api/v1/integrations/codex"),
        ("DELETE", "/api/v1/traces"),
        ("PATCH", ACCOUNT),
        ("POST", LOGOUT),
        ("DELETE", "/api/v1/auth/sessions/others"),
    ] {
        for bearer in [None, Some(secret), Some(join.as_str())] {
            let mut req = request(method, path, "", Value::Null)?;
            if let Some(token) = bearer {
                req.headers_mut()
                    .insert("authorization", format!("Bearer {token}").parse()?);
            }
            let res = app.clone().oneshot(req).await?;
            assert_eq!(res.status(), 401, "{method} {path}");
        }
    }
    assert_eq!(h.heartbeat(secret).await?, 200);
    Ok(())
}

// Covers: R-ACCESS-4 R-ACCESS-3
#[tokio::test]
async fn browser_writes_need_the_custom_header_and_cookies_never_authorize_agents() -> TestResult {
    let h = Harness::new()?;
    let app = router(h.state.clone());
    for path in [SETUP, LOGIN] {
        let mut req = request("POST", path, "", credentials())?;
        req.headers_mut().remove("x-tokonomi-request");
        let res = app.clone().oneshot(req).await?;
        assert_eq!(res.status(), 403);
    }
    let mut preflight = request("OPTIONS", LOGIN, "", Value::Null)?;
    preflight
        .headers_mut()
        .insert("origin", "https://elsewhere.test".parse()?);
    preflight
        .headers_mut()
        .insert("access-control-request-method", "POST".parse()?);
    assert!(
        !app.clone()
            .oneshot(preflight)
            .await?
            .headers()
            .contains_key("access-control-allow-origin")
    );
    let owner = create(&h, &app).await?;
    let cookie = owner.credential()?;
    let mut req = request("POST", LOGOUT, cookie, Value::Null)?;
    req.headers_mut().remove("x-tokonomi-request");
    assert_eq!(app.clone().oneshot(req).await?.status(), 403);
    get(&app, ACCOUNT, cookie).await?;
    for path in AGENT_BEARER_ROUTES {
        let res = app
            .clone()
            .oneshot(request("POST", path, cookie, json!({}))?)
            .await?;
        assert_eq!(res.status(), 401);
    }
    Ok(())
}

// Covers: R-OWNER-2 R-OWNER-3 R-OWNER-4 R-OWNER-5 R-IDENTITY-1
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replacement_expiry_and_competing_owner_claims() -> TestResult {
    let h = Harness::new()?;
    let app = router(h.state.clone());
    let old = h.state.issue_setup_code()?;
    let code = h.state.issue_setup_code()?;
    assert_ne!(code, old);
    assert_eq!(code.len(), 43);
    assert!(is_base64url(&code));
    for body in [credentials(), setup("invalid"), setup(&old)] {
        check(&app, request("POST", SETUP, "", body)?, 401).await?;
    }
    h.advance(TTL_US);
    check(&app, request("POST", SETUP, "", setup(&code))?, 401).await?;
    let valid = h.state.issue_setup_code()?;
    h.advance(TTL_US - 1);
    let first = request("POST", SETUP, "", setup(&valid))?;
    let mut second_body = setup(&valid);
    second_body["email"] = json!("other@example.test");
    let second = request("POST", SETUP, "", second_body)?;
    // Independently opened stores must agree on who consumed the code.
    let peer = router(HubState::open(
        &h.db_path(),
        h.clock.clone(),
        h.audit.clone(),
    )?);
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let claim = |service: axum::Router, request| {
        let ready = barrier.clone();
        tokio::spawn(async move {
            ready.wait().await;
            service.oneshot(request).await
        })
    };
    let (a, b) = tokio::try_join!(claim(app.clone(), first), claim(peer, second))?;
    let (a, b) = (a?, b?);
    let (winner, loser, email) = if a.status() == 201 {
        (a, b, EMAIL)
    } else {
        (b, a, "other@example.test")
    };
    assert_eq!(winner.status(), 201);
    assert_eq!(loser.status(), 409);
    assert!(!loser.headers().contains_key(SET_COOKIE));
    let cookie = winner.headers()[SET_COOKIE]
        .to_str()?
        .split(';')
        .next()
        .ok_or("cookie")?;
    assert_eq!(get(&app, ACCOUNT, cookie).await?["email"], email);
    check(&app, request("POST", SETUP, "", setup(&valid))?, 409).await?;
    assert!(h.state.issue_setup_code().is_err());
    Ok(())
}

// Covers: R-OWNER-5 R-OWNER-6 R-OWNER-7
#[tokio::test]
async fn invalid_details_leave_the_code_available_for_retry() -> TestResult {
    let h = Harness::new()?;
    let app = router(h.state.clone());
    let code = h.state.issue_setup_code()?;
    for (field, value) in [
        ("name", "  "),
        ("email", "@domain"),
        ("email", "a@"),
        ("email", "a b@c"),
        ("email", "a@b@c"),
        ("password", "Abc1234"),
        ("password", "lower123"),
        ("password", "NoDigits"),
        ("password", "Äbcdefg1"),
    ] {
        let mut body = setup(&code);
        body[field] = json!(value);
        check(&app, request("POST", SETUP, "", body)?, 400).await?;
    }
    let mut body = setup(&code);
    body["email"] = json!(" Owner@example.test ");
    body["name"] = json!("  Owner  ");
    body["password"] = json!("A1  🦀🦀");
    let reply = check(&app, request("POST", SETUP, "", body)?, 201).await?;
    assert_eq!(
        get(&app, ACCOUNT, reply.credential()?).await?["name"],
        "Owner"
    );
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, cases: 8, ..ProptestConfig::default() })]
    // Covers: R-OWNER-7
    #[test]
    fn password_length_counts_utf16_units(n in prop_oneof![0usize..6, 6usize..63, 63usize..80]) {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        runtime.block_on(async {
            let h = Harness::new()?;
            let app = router(h.state.clone());
            let mut body = setup(&h.state.issue_setup_code()?);
            body["password"] = json!(format!("A1{}", "x".repeat(n)));
            let status = if (6..=62).contains(&n) { 201 } else { 400 };
            check(&app, request("POST", SETUP, "", body)?, status).await?;
            Ok::<(), Box<dyn Error>>(())
        }).map_err(|e| TestCaseError::fail(e.to_string()))?;
    }
}

// Covers: R-LOGIN-1 R-LOGIN-2
#[tokio::test]
async fn login_does_not_disclose_account_and_counts_successes_across_ips() -> TestResult {
    let h = Harness::new()?;
    let app = router(h.state.clone());
    let missing = check(&app, request("POST", LOGIN, "", credentials())?, 401).await?;
    create(&h, &app).await?;
    h.advance(60_000_000);
    let bad = json!({"email":EMAIL,"password":"wrong"});
    for body in [
        json!({"email":"missing@example.test","password":PASSWORD}),
        bad.clone(),
    ] {
        let reply = check(&app, request("POST", LOGIN, "", body)?, 401).await?;
        assert_eq!(reply.body, missing.body);
        assert!(reply.cookie.is_empty());
    }
    login(&app).await?;
    for _ in 0..3 {
        check(&app, request("POST", LOGIN, "", bad.clone())?, 401).await?;
    }
    let mixed = json!({"email":" OWNER@example.test ","password":PASSWORD});
    h.advance(59_999_999);
    let mut req = request("POST", LOGIN, "", mixed.clone())?;
    req.extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 2], 8888))));
    check(&app, req, 429).await?;
    h.advance(1);
    check(&app, request("POST", LOGIN, "", mixed)?, 200).await?;
    Ok(())
}

// Covers: R-LOGIN-2
#[tokio::test]
async fn ip_window_ignores_forwarded_headers_and_expires_after_five_minutes() -> TestResult {
    let h = Harness::new()?;
    let app = router(h.state.clone());
    for n in 0..=1000 {
        let mut req = request(
            "POST",
            LOGIN,
            "",
            json!({"email":format!("owner{n}@example.test"),"password":PASSWORD}),
        )?;
        req.headers_mut().insert(
            "x-forwarded-for",
            format!("192.0.2.{}", n % 250 + 1).parse()?,
        );
        let res = app.clone().oneshot(req).await?;
        assert_eq!(
            res.status(),
            if n < 1000 { 401 } else { 429 },
            "attempt {}",
            n + 1
        );
    }
    h.advance(300_000_000);
    check(&app, request("POST", LOGIN, "", credentials())?, 401).await?;
    Ok(())
}

// Covers: R-BROWSER-1 R-BROWSER-2 R-IDENTITY-3
#[tokio::test]
async fn persistent_cookie_renews_only_inside_final_42_hours_and_expires_on_time() -> TestResult {
    let h = Harness::new()?;
    let config = h.dir.path().join("config.json");
    std::fs::write(
        &config,
        r#"{"hub":{"server":{"url":"https://hub.example.test"}}}"#,
    )?;
    let app = router(h.state.clone().with_config(&config)?);
    let first = create(&h, &app).await?;
    let attrs = first.cookie.to_lowercase();
    for part in [
        "httponly",
        "samesite=lax",
        "path=/",
        "secure",
        "max-age=604800",
    ] {
        assert!(
            attrs.split(';').map(str::trim).any(|v| v == part),
            "missing {part}"
        );
    }
    assert!(!attrs.contains("domain="));
    let other = login(&app).await?;
    assert_ne!(first.credential()?, other.credential()?);
    h.advance(126 * HOUR);
    let exact = check(
        &app,
        request("GET", ACCOUNT, first.credential()?, Value::Null)?,
        200,
    )
    .await?;
    assert!(exact.cookie.is_empty());
    h.advance(1);
    let renewed = check(
        &app,
        request("GET", ACCOUNT, first.credential()?, Value::Null)?,
        200,
    )
    .await?;
    assert!(renewed.cookie.to_lowercase().contains("max-age=604800"));
    h.advance(42 * HOUR - 1);
    denied(&app, other.credential()?).await?;
    get(&app, ACCOUNT, renewed.credential()?).await?;
    h.advance(126 * HOUR + 1);
    denied(&app, renewed.credential()?).await
}

// Covers: R-ACCESS-5 R-IDENTITY-2 R-IDENTITY-3 R-ACCOUNT-1
#[tokio::test]
async fn durable_identity_keeps_credentials_private_and_revocations_across_reopen() -> TestResult {
    let h = Harness::new()?;
    let app = router(
        h.state
            .clone()
            .with_config(&h.dir.path().join("config.json"))?,
    );
    let code = h.state.issue_setup_code()?;
    let before = read_store_bytes(&h.db_path())?;
    let owner = check(&app, request("POST", SETUP, "", setup(&code))?, 201).await?;
    let cookie = owner.credential()?;
    let token = cookie.split_once('=').ok_or("cookie")?.1;
    let account = get(&app, ACCOUNT, cookie).await?;
    assert!(account["user_id"].as_str().is_some_and(|id| !id.is_empty()));
    assert_eq!(
        account,
        json!({"user_id":account["user_id"],"name":"Owner","email":EMAIL})
    );
    let other = login(&app).await?;
    let logout = check(
        &app,
        request("POST", LOGOUT, other.credential()?, Value::Null)?,
        204,
    )
    .await?;
    assert!(logout.cookie.to_lowercase().contains("max-age=0"));
    let bytes = read_store_bytes(&h.db_path())?;
    assert!(contains(&bytes, "$argon2id$"));
    for (data, secret) in [(&before, code.as_str()), (&bytes, token)] {
        let digest = Sha256::digest(secret.as_bytes());
        assert!(
            data.windows(digest.len()).any(|d| d == digest.as_slice())
                || contains(data, &format!("{digest:x}"))
        );
    }
    let outputs = format!(
        "{} {} {} {} {}",
        owner.body,
        other.body,
        account,
        h.audit_text()?,
        std::fs::read_to_string(h.dir.path().join("config.json"))?
    );
    for secret in [PASSWORD, &code, token] {
        assert!(
            !contains(&before, secret) && !contains(&bytes, secret) && !outputs.contains(secret)
        );
    }
    drop(app);
    let reopened = router(HubState::open(
        &h.db_path(),
        h.clock.clone(),
        h.audit.clone(),
    )?);
    assert_eq!(get(&reopened, ACCOUNT, cookie).await?, account);
    denied(&reopened, other.credential()?).await?;
    Ok(())
}

// Covers: R-BROWSER-3 R-BROWSER-4 R-BROWSER-5 R-IDENTITY-2
#[tokio::test]
async fn targeted_and_bulk_signout_close_only_affected_streams() -> TestResult {
    let h = Harness::new()?;
    let app = router(h.state.clone());
    let a = create(&h, &app).await?;
    let b = login(&app).await?;
    let (here, there) = (a.credential()?, b.credential()?);
    let sessions = get(&app, SESSIONS, here).await?;
    let rows = sessions["sessions"].as_array().ok_or("sessions")?;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows.iter().filter(|s| s["current"] == true).count(), 1);
    let remote = rows
        .iter()
        .find(|s| s["current"] == false)
        .ok_or("remote session")?;
    let id = remote["id"].as_str().ok_or("session id")?;
    assert!(
        remote["browser"]
            .as_str()
            .is_some_and(|s| s.contains("Chrome"))
    );
    assert!(remote["os"].as_str().is_some_and(|s| s.contains("Mac")));
    assert_eq!(remote["last_active_at_us"], h.clock.now_us());
    let (key, token) = there.split_once('=').ok_or("cookie")?;
    assert!(!sessions.to_string().contains(token));
    denied(&app, &format!("{key}={id}")).await?;
    let stream = app
        .clone()
        .oneshot(request("GET", "/api/v1/stream", there, Value::Null)?)
        .await?;
    assert_eq!(stream.status(), 200);
    let mut body = stream.into_body();
    check(
        &app,
        request("DELETE", &format!("{SESSIONS}/missing"), here, Value::Null)?,
        404,
    )
    .await?;
    get(&app, ACCOUNT, there).await?;
    check(
        &app,
        request("DELETE", &format!("{SESSIONS}/{id}"), here, Value::Null)?,
        204,
    )
    .await?;
    denied(&app, there).await?;
    tokio::time::timeout(Duration::from_secs(2), async {
        while let Some(frame) = body.frame().await {
            let frame = frame?;
            if let Some(data) = frame.data_ref() {
                assert!(!contains(data, "usage_updated") && !contains(data, "machine_heartbeat"));
            }
        }
        Ok::<(), axum::Error>(())
    })
    .await??;
    let c = login(&app).await?;
    let d = login(&app).await?;
    check(
        &app,
        request("DELETE", &format!("{SESSIONS}/others"), here, Value::Null)?,
        204,
    )
    .await?;
    denied(&app, c.credential()?).await?;
    denied(&app, d.credential()?).await?;
    assert_eq!(
        get(&app, SESSIONS, here).await?["sessions"]
            .as_array()
            .ok_or("sessions")?
            .len(),
        1
    );
    Ok(())
}

// Covers: R-ACCOUNT-1 R-ACCOUNT-2 R-ACCOUNT-3 R-IDENTITY-4 R-OWNER-6 R-OWNER-7
#[tokio::test]
async fn account_edits_are_atomic_and_only_password_replacement_revokes_every_browser() -> TestResult
{
    let h = Harness::new()?;
    let app = router(h.state.clone());
    let owner = create(&h, &app).await?;
    let cookie = owner.credential()?;
    let other = login(&app).await?;
    let join = h.state.create_join_token(None)?;
    let (_, machine) = h.enroll(&join.join_token, "laptop").await?;
    let secret = machine["machine_secret"].as_str().ok_or("secret")?;
    let original = get(&app, ACCOUNT, cookie).await?;
    let patch = |body| request("PATCH", ACCOUNT, cookie, body);
    for (body, status) in [
        (json!({"email":"new@example.test","name":"Changed"}), 403),
        (
            json!({"password":"Newpass1","current_password":"wrong"}),
            403,
        ),
        (json!({"name":"  "}), 400),
        (json!({"email":"bad","current_password":PASSWORD}), 400),
        (
            json!({"name":"Changed","password":"weak","current_password":PASSWORD}),
            400,
        ),
    ] {
        check(&app, patch(body)?, status).await?;
        assert_eq!(get(&app, ACCOUNT, other.credential()?).await?, original);
    }
    for body in [
        json!({"name":"Updated"}),
        json!({"email":"new@example.test","current_password":PASSWORD}),
    ] {
        assert!(
            app.clone()
                .oneshot(patch(body)?)
                .await?
                .status()
                .is_success()
        );
    }
    let updated = get(&app, ACCOUNT, other.credential()?).await?;
    assert_eq!(
        updated,
        json!({"user_id":original["user_id"],"name":"Updated","email":"new@example.test"})
    );
    assert!(
        app.clone()
            .oneshot(patch(
                json!({"password":"Newpass1","current_password":PASSWORD})
            )?)
            .await?
            .status()
            .is_success()
    );
    denied(&app, cookie).await?;
    denied(&app, other.credential()?).await?;
    for (password, status) in [(PASSWORD, 401), ("Newpass1", 200)] {
        let reply = check(
            &app,
            request(
                "POST",
                LOGIN,
                "",
                json!({"email":"new@example.test","password":password}),
            )?,
            status,
        )
        .await?;
        if status == 200 {
            assert_eq!(get(&app, ACCOUNT, reply.credential()?).await?, updated);
        }
    }
    assert_eq!(h.heartbeat(secret).await?, 200);
    Ok(())
}
