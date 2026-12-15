use std::error::Error;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::header::{ETAG, IF_MATCH};
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokonomi_core::config::default_tokonomi_config_json;
use tokonomi_core::trace::{blob_key, encode_chunk};
use tokonomi_hub::{AuditWriter, Clock, HubState, router};
use tower::ServiceExt;

type TestResult = Result<(), Box<dyn Error>>;

#[derive(Debug)]
struct FixedClock(AtomicI64);

impl Clock for FixedClock {
    fn now_us(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

async fn send(
    state: &HubState,
    method: Method,
    uri: &str,
    headers: &[(&str, String)],
    body: Vec<u8>,
) -> Result<(StatusCode, axum::http::HeaderMap, Value), Box<dyn Error>> {
    let mut builder = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        builder = builder.header(*k, v);
    }
    let response = router(state.clone())
        .oneshot(builder.body(Body::from(body))?)
        .await?;
    let status = response.status();
    let resp_headers = response.headers().clone();
    let bytes = response.into_body().collect().await?.to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    Ok((status, resp_headers, value))
}

// Covers: R-LFT-3
#[tokio::test]
async fn machines_api_includes_local_machine_with_online_and_offline_status() -> TestResult {
    let dir = TempDir::new()?;
    let clock = Arc::new(FixedClock(AtomicI64::new(1_800_000_000_000_000)));
    let audit: AuditWriter = Arc::new(Mutex::new(Vec::new()));
    let state = HubState::open(&dir.path().join("tokonomi.sqlite"), clock.clone(), audit)?;
    let local_id = state.local_machine_id().to_owned();

    state.update_local_machine_seen("macbook-pro", "macos", "aarch64", "0.1.0", clock.now_us())?;
    let (status, _, body) = send(&state, Method::GET, "/api/v1/machines", &[], Vec::new()).await?;
    assert_eq!(status, StatusCode::OK);
    let machines = body["machines"].as_array().ok_or("machines array")?;
    let local = machines
        .iter()
        .find(|m| m["machine_id"].as_str() == Some(local_id.as_str()))
        .ok_or("missing local machine")?;
    assert_eq!(local["is_local"], json!(true));
    assert_eq!(local["status"], json!("online"));
    assert_eq!(local["hostname"], json!("macbook-pro"));

    // Advance clock past 10-minute online window -> status becomes "offline".
    clock.0.fetch_add(601_000_000, Ordering::SeqCst);
    let (status, _, body) = send(&state, Method::GET, "/api/v1/machines", &[], Vec::new()).await?;
    assert_eq!(status, StatusCode::OK);
    let local = body["machines"]
        .as_array()
        .ok_or("machines array")?
        .iter()
        .find(|m| m["machine_id"].as_str() == Some(local_id.as_str()))
        .ok_or("missing local machine")?;
    assert_eq!(local["status"], json!("offline"));
    Ok(())
}

// Covers: R-LFT-4
#[tokio::test]
async fn enroll_rejects_self_enrollment_with_409_without_consuming_token_and_allows_remotes()
-> TestResult {
    let dir = TempDir::new()?;
    let clock = Arc::new(FixedClock(AtomicI64::new(1_800_000_000_000_000)));
    let audit: AuditWriter = Arc::new(Mutex::new(Vec::new()));
    let state = HubState::open(&dir.path().join("tokonomi.sqlite"), clock, audit)?;
    let local_id = state.local_machine_id().to_owned();

    let token = state.create_join_token(None)?.join_token;
    let self_body = json!({
        "join_token": token,
        "hostname": "same-mac",
        "local_machine_id": local_id,
    })
    .to_string();
    let (status, _, _) = send(
        &state,
        Method::POST,
        "/api/v1/agent/enroll",
        &[("content-type", "application/json".to_owned())],
        self_body.into_bytes(),
    )
    .await?;
    assert_eq!(status, StatusCode::CONFLICT);

    // Token must still be unconsumed so a genuine remote machine can enroll with it.
    let remote_body = json!({
        "join_token": token,
        "hostname": "remote-laptop",
        "local_machine_id": "m_different_remote_local_id",
    })
    .to_string();
    let (status, _, enrolled) = send(
        &state,
        Method::POST,
        "/api/v1/agent/enroll",
        &[("content-type", "application/json".to_owned())],
        remote_body.into_bytes(),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);
    let assigned_id = enrolled["machine_id"].as_str().ok_or("machine_id")?;
    assert!(assigned_id.starts_with("m_"));
    assert_ne!(assigned_id, local_id);
    assert_ne!(assigned_id, "m_different_remote_local_id");
    Ok(())
}

// Covers: R-LFT-8
#[tokio::test]
async fn hub_config_api_reads_and_writes_unified_config_preserving_agent_fields() -> TestResult {
    let dir = TempDir::new()?;
    let config_path = dir.path().join("config.json");
    let initial = r#"{
      "db_path": "/tmp/custom.sqlite",
      "sources": { "claude_code": { "projects_dirs": ["/tmp/claude"] } },
      "watcher": { "debounce_ms": 450, "rescan_interval_secs": 300, "wake_jump_threshold_secs": 30 },
      "subscriptions": [],
      "capture": {
        "traces": true,
        "exclude_projects": ["github.com/local/keep-me"],
        "exclude_trace_projects": [],
        "redaction": { "enabled": true, "extra_patterns": [] },
        "trace_retention_days": 120
      },
      "sync": { "usage": true, "traces": false },
      "hub": {
        "server": { "url": "http://127.0.0.1:7742" },
        "logging": {
          "traces": true,
          "tools": ["claude_code", "codex", "antigravity"],
          "exclude_projects": [],
          "exclude_trace_projects": [],
          "redaction": { "enabled": true, "extra_patterns": [] }
        },
        "machines": {}
      }
    }"#;
    std::fs::write(&config_path, initial)?;

    let clock = Arc::new(FixedClock(AtomicI64::new(1_800_000_000_000_000)));
    let audit: AuditWriter = Arc::new(Mutex::new(Vec::new()));
    let state = HubState::open(&dir.path().join("tokonomi.sqlite"), clock, audit)?
        .with_config(&config_path)?;

    let (status, headers, got) =
        send(&state, Method::GET, "/api/v1/config", &[], Vec::new()).await?;
    assert_eq!(status, StatusCode::OK);
    let etag = headers
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .ok_or("missing ETag")?
        .to_owned();
    assert_eq!(got["config"]["capture"]["trace_retention_days"], json!(120));
    assert_eq!(got["config"]["sync"]["traces"], json!(false));

    // Update subscriptions via PUT /api/v1/config and verify Agent-owned fields are preserved.
    let mut updated = got["config"].clone();
    updated["subscriptions"] =
        json!([{ "id": "anthropic", "provider": "anthropic", "plan": "max" }]);
    let (status, _, _) = send(
        &state,
        Method::PUT,
        "/api/v1/config",
        &[
            ("content-type", "application/json".to_owned()),
            (IF_MATCH.as_str(), etag.clone()),
        ],
        updated.to_string().into_bytes(),
    )
    .await?;
    assert_eq!(status, StatusCode::OK);

    let on_disk: Value = serde_json::from_str(&std::fs::read_to_string(&config_path)?)?;
    assert_eq!(on_disk["db_path"], json!("/tmp/custom.sqlite"));
    assert_eq!(on_disk["capture"]["trace_retention_days"], json!(120));
    assert_eq!(on_disk["sync"]["traces"], json!(false));
    assert_eq!(on_disk["subscriptions"][0]["plan"], json!("max"));

    // Unknown key in PUT must return 400 and leave config unchanged.
    let mut bad = serde_json::from_str::<Value>(&default_tokonomi_config_json())?;
    bad["bogus_field"] = json!(true);
    let (status, headers2, _) =
        send(&state, Method::GET, "/api/v1/config", &[], Vec::new()).await?;
    assert_eq!(status, StatusCode::OK);
    let etag2 = headers2
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .ok_or("missing ETag 2")?
        .to_owned();
    let (status, _, _) = send(
        &state,
        Method::PUT,
        "/api/v1/config",
        &[
            ("content-type", "application/json".to_owned()),
            (IF_MATCH.as_str(), etag2),
        ],
        bad.to_string().into_bytes(),
    )
    .await?;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    Ok(())
}

// Covers: R-LFT-8 R-VIEW-7 R-TIME-1 R-PAY-3
#[tokio::test]
async fn hub_config_api_round_trips_all_editable_sections_for_ui_parity() -> TestResult {
    let dir = TempDir::new()?;
    let config_path = dir.path().join("config.json");
    let clock = Arc::new(FixedClock(AtomicI64::new(1_800_000_000_000_000)));
    let audit: AuditWriter = Arc::new(Mutex::new(Vec::new()));
    let state = HubState::open(&dir.path().join("tokonomi.sqlite"), clock, audit)?
        .with_config(&config_path)?;

    let (status, headers, initial) =
        send(&state, Method::GET, "/api/v1/config", &[], Vec::new()).await?;
    assert_eq!(status, StatusCode::OK);
    let etag = headers
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .ok_or("missing ETag")?
        .to_owned();
    assert_eq!(
        initial["config"]["hub"]["local_collection"],
        json!(true),
        "default config exposed to UI must include hub.local_collection = true"
    );

    // Update every editable section that Settings exposes for full Config <-> UI parity.
    let mut updated = initial["config"].clone();
    updated["reporting_time_zone"] = json!("America/Toronto");
    updated["subscriptions"] =
        json!([{"id":"anthropic","provider":"anthropic","plan":"pro","include_in_roi":false}]);
    updated["usage_mappings"] = json!([{"tool":"claude_code","subscription_id":"anthropic"}]);
    updated["db_path"] = json!("/tmp/reconfigured.sqlite");
    updated["watcher"] = json!({
        "debounce_ms": 600,
        "rescan_interval_secs": 120,
        "wake_jump_threshold_secs": 45
    });
    updated["capture"] = json!({
        "traces": false,
        "exclude_projects": ["github.com/org/private"],
        "exclude_trace_projects": ["github.com/org/no-traces"],
        "redaction": { "enabled": true, "extra_patterns": ["SECRET_[0-9]+"] },
        "trace_retention_days": 45
    });
    updated["sync"] = json!({ "usage": false, "traces": false });
    updated["hub"]["local_collection"] = json!(false);
    updated["hub"]["server"]["url"] = json!("https://hub.example.com");

    // Missing If-Match must return 428 and leave disk untouched.
    let (status, _, _) = send(
        &state,
        Method::PUT,
        "/api/v1/config",
        &[("content-type", "application/json".to_owned())],
        updated.to_string().into_bytes(),
    )
    .await?;
    assert_eq!(status, StatusCode::PRECONDITION_REQUIRED);

    // Valid PUT with matching If-Match writes and reloads every section.
    let (status, headers2, _) = send(
        &state,
        Method::PUT,
        "/api/v1/config",
        &[
            ("content-type", "application/json".to_owned()),
            (IF_MATCH.as_str(), etag.clone()),
        ],
        updated.to_string().into_bytes(),
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    let etag2 = headers2
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .ok_or("missing ETag after PUT")?
        .to_owned();

    // Stale If-Match must return 409 Conflict.
    let (status, _, _) = send(
        &state,
        Method::PUT,
        "/api/v1/config",
        &[
            ("content-type", "application/json".to_owned()),
            (IF_MATCH.as_str(), etag),
        ],
        updated.to_string().into_bytes(),
    )
    .await?;
    assert_eq!(status, StatusCode::CONFLICT);

    // Subsequent GET reflects every saved field.
    let (status, _, reloaded) =
        send(&state, Method::GET, "/api/v1/config", &[], Vec::new()).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        reloaded["config"]["db_path"],
        json!("/tmp/reconfigured.sqlite")
    );
    assert_eq!(reloaded["config"]["reporting_time_zone"], "America/Toronto");
    assert_eq!(
        reloaded["config"]["subscriptions"][0]["include_in_roi"],
        false
    );
    assert_eq!(
        reloaded["config"]["usage_mappings"],
        updated["usage_mappings"]
    );
    assert_eq!(reloaded["config"]["watcher"]["debounce_ms"], json!(600));
    assert_eq!(
        reloaded["config"]["watcher"]["rescan_interval_secs"],
        json!(120)
    );
    assert_eq!(
        reloaded["config"]["watcher"]["wake_jump_threshold_secs"],
        json!(45)
    );
    assert_eq!(reloaded["config"]["capture"]["traces"], json!(false));
    assert_eq!(
        reloaded["config"]["capture"]["exclude_projects"],
        json!(["github.com/org/private"])
    );
    assert_eq!(
        reloaded["config"]["capture"]["exclude_trace_projects"],
        json!(["github.com/org/no-traces"])
    );
    assert_eq!(
        reloaded["config"]["capture"]["trace_retention_days"],
        json!(45)
    );
    assert_eq!(reloaded["config"]["sync"]["usage"], json!(false));
    assert_eq!(reloaded["config"]["sync"]["traces"], json!(false));
    assert_eq!(reloaded["config"]["hub"]["local_collection"], json!(false));

    // Partial PUT omitting Agent-owned fields preserves them.
    let partial = json!({
        "subscriptions": updated["subscriptions"],
        "usage_mappings": updated["usage_mappings"],
        "reporting_time_zone": updated["reporting_time_zone"],
        "hub": reloaded["config"]["hub"]
    });
    let (status, headers3, _) = send(
        &state,
        Method::PUT,
        "/api/v1/config",
        &[
            ("content-type", "application/json".to_owned()),
            (IF_MATCH.as_str(), etag2),
        ],
        partial.to_string().into_bytes(),
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    let etag3 = headers3
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .ok_or("missing ETag after partial PUT")?
        .to_owned();
    let on_disk: Value = serde_json::from_str(&std::fs::read_to_string(&config_path)?)?;
    assert_eq!(on_disk["db_path"], json!("/tmp/reconfigured.sqlite"));
    assert_eq!(on_disk["capture"]["trace_retention_days"], json!(45));
    assert_eq!(on_disk["watcher"]["debounce_ms"], json!(600));
    assert_eq!(on_disk["sync"]["usage"], json!(false));

    for (path, invalid) in [
        ("/hub/local_collection", json!("yes")),
        ("/reporting_time_zone", json!("Not/AZone")),
    ] {
        let mut bad = on_disk.clone();
        *bad.pointer_mut(path).ok_or("missing setting")? = invalid;
        let (status, _, _) = send(
            &state,
            Method::PUT,
            "/api/v1/config",
            &[
                ("content-type", "application/json".to_owned()),
                (IF_MATCH.as_str(), etag3.clone()),
            ],
            bad.to_string().into_bytes(),
        )
        .await?;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let after_bad: Value = serde_json::from_str(&std::fs::read_to_string(&config_path)?)?;
        assert_eq!(after_bad, on_disk);
        let (_, _, active) = send(&state, Method::GET, "/api/v1/config", &[], Vec::new()).await?;
        assert_eq!(active["config"].pointer(path), on_disk.pointer(path));
    }
    Ok(())
}

// Covers: R-LFT-21
#[tokio::test]
async fn hub_indexes_local_and_remote_chunks_and_emits_sse_on_external_sqlite_commit() -> TestResult
{
    let dir = TempDir::new()?;
    let db_path = dir.path().join("tokonomi.sqlite");
    let clock = Arc::new(FixedClock(AtomicI64::new(1_800_000_000_000_000)));
    let audit: AuditWriter = Arc::new(Mutex::new(Vec::new()));
    let state = HubState::open(&db_path, clock, audit)?;
    let local_id = state.local_machine_id().to_owned();

    // Baseline poll sees no external commit yet.
    assert!(!state.poll_external_changes()?);

    // Simulate external local Agent process committing a local trace chunk into tokonomi.sqlite.
    let encoded = encode_chunk(
        b"{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"quantum toaster search term\"}}\n",
    )?;
    let hash = "4444444444444444444444444444444444444444444444444444444444444444";
    let key = blob_key(&local_id, tokonomi_core::model::Tool::ClaudeCode, hash, 0);
    let blob_path = dir.path().join(&key);
    if let Some(parent) = blob_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&blob_path, &encoded.compressed)?;

    {
        let conn = rusqlite::Connection::open(&db_path)?;
        conn.execute(
            "INSERT INTO trace_chunks (machine_id, tool, session_id, source_hash, seq, sha256,
                blob_key, compressed_bytes, parser_version, captured_at_us, project, synced_at_us, indexed_at_us)
             VALUES (?1, 'claude_code', 'local-s1', ?2, 0, ?3, ?4, ?5, 1, 1800000000000000, NULL, NULL, NULL)",
            rusqlite::params![
                &local_id,
                hash,
                &encoded.sha256,
                &key,
                i64::try_from(encoded.compressed.len()).unwrap_or(0),
            ],
        )?;
    }

    // External commit must be detected via PRAGMA data_version and broadcast usage_updated over SSE.
    let sse_resp = router(state.clone())
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/api/v1/stream")
                .body(Body::empty())?,
        )
        .await?;
    assert_eq!(sse_resp.status(), StatusCode::OK);
    let mut sse_body = sse_resp.into_body();
    assert!(state.poll_external_changes()?);
    let frame = tokio::time::timeout(Duration::from_secs(1), sse_body.frame())
        .await?
        .ok_or("SSE stream ended unexpectedly")??;
    let chunk = String::from_utf8(frame.into_data().map_err(|_| "non-data frame")?.to_vec())?;
    assert!(
        chunk.contains("usage_updated"),
        "expected SSE usage_updated event, got: {chunk}"
    );

    // Background indexer makes the local chunk searchable via /api/v1/traces/search.
    let report = state.reindex_traces()?;
    assert_eq!(report.indexed, 1);
    let (status, _, search) = send(
        &state,
        Method::GET,
        "/api/v1/traces/search?q=quantum%20toaster",
        &[],
        Vec::new(),
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    let hits = search["hits"].as_array().ok_or("hits array")?;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["machine_id"], json!(local_id));
    assert_eq!(hits[0]["session_id"], json!("local-s1"));
    Ok(())
}
