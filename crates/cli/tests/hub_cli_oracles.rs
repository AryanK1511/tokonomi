#![cfg(feature = "hub")]

use std::error::Error;
use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tokonomi_cli::cli::run_cli;
use tokonomi_core::trace::encode_chunk;
use tokonomi_hub::{AuditWriter, HubState, SystemClock, router};
use tower::ServiceExt;

type TestResult = Result<(), Box<dyn Error>>;

async fn post(
    state: &HubState,
    uri: &str,
    headers: &[(&str, String)],
    body: Vec<u8>,
) -> Result<Value, Box<dyn Error>> {
    let mut builder = Request::builder().method("POST").uri(uri);
    for (k, v) in headers {
        builder = builder.header(*k, v);
    }
    let response = router(state.clone())
        .oneshot(builder.body(Body::from(body))?)
        .await?;
    let bytes = response.into_body().collect().await?.to_bytes();
    Ok(serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn enroll(state: &HubState, hostname: &str) -> Result<(String, String), Box<dyn Error>> {
    let token = state.create_join_token(None)?.join_token;
    let body = json!({ "join_token": token, "hostname": hostname }).to_string();
    let enrolled = post(state, "/api/v1/agent/enroll", &[], body.into_bytes()).await?;
    Ok((
        enrolled["machine_id"]
            .as_str()
            .ok_or("machine_id")?
            .to_owned(),
        enrolled["machine_secret"]
            .as_str()
            .ok_or("secret")?
            .to_owned(),
    ))
}

async fn upload(state: &HubState, secret: &str, session: &str) -> TestResult {
    let encoded = encode_chunk(
        b"{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hello hub\"}}\n",
    )?;
    let headers = [
        ("authorization", format!("Bearer {secret}")),
        ("x-tokonomi-tool", "claude_code".to_owned()),
        ("x-tokonomi-session-id", session.to_owned()),
        ("x-tokonomi-source-hash", format!("{:0>64}", session.len())),
        ("x-tokonomi-seq", "0".to_owned()),
        ("x-tokonomi-sha256", encoded.sha256.clone()),
    ];
    post(
        state,
        "/api/v1/agent/traces/chunks",
        &headers,
        encoded.compressed,
    )
    .await?;
    Ok(())
}

fn open(db: &Path) -> Result<HubState, Box<dyn Error>> {
    let audit: AuditWriter = Arc::new(Mutex::new(Vec::new()));
    Ok(HubState::open(db, Arc::new(SystemClock), audit)?)
}

fn hub(db: &Path, args: &[&str]) -> Result<String, Box<dyn Error>> {
    let db = db.to_string_lossy().into_owned();
    let mut argv = vec!["tokonomi", "hub"];
    argv.extend_from_slice(args);
    argv.extend_from_slice(&["--db", &db, "--config", "/nonexistent/config.json"]);
    Ok(run_cli(argv)?)
}

// Covers: R-HUB-5
#[tokio::test]
async fn machine_list_prints_id_hostname_and_status_in_creation_order() -> TestResult {
    let dir = tempfile::TempDir::new()?;
    let db = dir.path().join("tokonomi.sqlite");
    let state = open(&db)?;
    let (first, _) = enroll(&state, "alpha").await?;
    let (second, _) = enroll(&state, "beta").await?;
    state.revoke_machine(&second)?;
    drop(state);

    let local = open(&db)?.local_machine_id().to_owned();
    let out = hub(&db, &["machine", "list"])?;
    assert_eq!(
        out,
        format!("{local}\tlocalhost\tactive\n{first}\talpha\tactive\n{second}\tbeta\trevoked\n")
    );
    Ok(())
}

// Covers: R-HUB-6
#[tokio::test]
async fn traces_reindex_reports_counts_and_warnings() -> TestResult {
    let dir = tempfile::TempDir::new()?;
    let db = dir.path().join("tokonomi.sqlite");
    let state = open(&db)?;
    let (_, secret) = enroll(&state, "alpha").await?;
    upload(&state, &secret, "s1").await?;
    upload(&state, &secret, "s22").await?;
    drop(state);
    let blob = std::fs::read_dir(dir.path().join("traces"))?
        .flatten()
        .next()
        .ok_or("machine dir")?
        .path();
    let mut stack = vec![blob];
    let mut victim = None;
    while let Some(p) = stack.pop() {
        if p.is_dir() {
            stack.extend(std::fs::read_dir(&p)?.flatten().map(|e| e.path()));
        } else {
            victim = Some(p);
        }
    }
    std::fs::remove_file(victim.ok_or("blob file")?)?;

    let out = hub(&db, &["traces", "reindex"])?;
    assert!(
        out.starts_with("Reindexed 1 trace chunks (1 skipped)\n"),
        "{out}"
    );
    assert!(out.contains("\nwarning: "), "{out}");
    Ok(())
}

// Covers: R-HUB-7
#[tokio::test]
async fn traces_delete_targets_and_usage_errors() -> TestResult {
    let dir = tempfile::TempDir::new()?;
    let db = dir.path().join("tokonomi.sqlite");
    let state = open(&db)?;
    let (machine, secret) = enroll(&state, "alpha").await?;
    upload(&state, &secret, "s1").await?;
    upload(&state, &secret, "s22").await?;
    drop(state);

    assert!(hub(&db, &["traces", "delete"]).is_err());
    assert!(
        hub(
            &db,
            &["traces", "delete", "--session", &machine, "cursor", "s1"]
        )
        .is_err()
    );
    assert_eq!(open(&db)?.store().list_trace_chunks(None)?.len(), 2);

    let out = hub(
        &db,
        &[
            "traces",
            "delete",
            "--session",
            &machine,
            "claude_code",
            "s1",
        ],
    )?;
    assert_eq!(out, "Deleted 1 trace chunks\n");
    let out = hub(&db, &["traces", "delete", "--machine", &machine])?;
    assert_eq!(out, "Deleted 1 trace chunks\n");
    assert_eq!(
        hub(&db, &["traces", "delete", "--project", "nothing"])?,
        "Deleted 0 trace chunks\n"
    );
    assert!(open(&db)?.store().list_trace_chunks(None)?.is_empty());
    Ok(())
}
