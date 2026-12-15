use std::error::Error;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokonomi_core::trace::encode_chunk;
use tokonomi_hub::{AuditWriter, Clock, HubState, TRACE_INDEX_INTERVAL, router};
use tokonomi_store::hub::SearchFilter;
use tower::ServiceExt;

type TestResult = Result<(), Box<dyn Error>>;

const SOURCE_HASH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CLAUDE_TRACE: &[u8] = b"{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"refactor the zeppelin module\"}}\n";

#[derive(Debug)]
struct FixedClock(AtomicI64);

impl Clock for FixedClock {
    fn now_us(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

struct Hub {
    dir: TempDir,
    state: HubState,
}

impl Hub {
    fn new(logging: Value) -> Result<Self, Box<dyn Error>> {
        let dir = TempDir::new()?;
        let audit: AuditWriter = Arc::new(Mutex::new(Vec::new()));
        let config = dir.path().join("config.json");
        let mut cfg: Value =
            serde_json::from_str(&tokonomi_core::config::default_tokonomi_config_json())?;
        if let (Some(target), Some(patch)) =
            (cfg["hub"]["logging"].as_object_mut(), logging.as_object())
        {
            for (k, v) in patch {
                target.insert(k.clone(), v.clone());
            }
        }
        std::fs::write(&config, cfg.to_string())?;
        let state = HubState::open(
            &dir.path().join("tokonomi.sqlite"),
            Arc::new(FixedClock(AtomicI64::new(1_800_000_000_000_000))),
            audit,
        )?
        .with_config(&config)?;
        Ok(Self { dir, state })
    }

    async fn send(
        &self,
        uri: &str,
        headers: &[(&str, String)],
        body: Vec<u8>,
    ) -> Result<(StatusCode, Value), Box<dyn Error>> {
        let mut builder = Request::builder().method("POST").uri(uri);
        for (k, v) in headers {
            builder = builder.header(*k, v);
        }
        let response = router(self.state.clone())
            .oneshot(builder.body(Body::from(body))?)
            .await?;
        let status = response.status();
        let bytes = response.into_body().collect().await?.to_bytes();
        let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        Ok((status, value))
    }

    async fn enroll(&self) -> Result<String, Box<dyn Error>> {
        let (_, token) = self
            .send(
                "/api/v1/join-tokens",
                &[("content-type", "application/json".to_owned())],
                b"{}".to_vec(),
            )
            .await?;
        let body = json!({ "join_token": token["join_token"], "hostname": "box" }).to_string();
        let (status, enrolled) = self
            .send(
                "/api/v1/agent/enroll",
                &[("content-type", "application/json".to_owned())],
                body.into_bytes(),
            )
            .await?;
        assert_eq!(status, StatusCode::CREATED);
        Ok(enrolled["machine_secret"]
            .as_str()
            .ok_or("secret")?
            .to_owned())
    }

    async fn upload(
        &self,
        secret: &str,
        overrides: &[(&str, Option<&str>)],
        raw: &[u8],
    ) -> Result<(StatusCode, Value), Box<dyn Error>> {
        let encoded = encode_chunk(raw)?;
        let mut headers: Vec<(&str, String)> = vec![
            ("authorization", format!("Bearer {secret}")),
            ("content-type", "application/zstd".to_owned()),
            ("x-tokonomi-tool", "claude_code".to_owned()),
            ("x-tokonomi-session-id", "s1".to_owned()),
            ("x-tokonomi-source-hash", SOURCE_HASH.to_owned()),
            ("x-tokonomi-seq", "0".to_owned()),
            ("x-tokonomi-sha256", encoded.sha256.clone()),
        ];
        for (name, value) in overrides {
            headers.retain(|(k, _)| k != name);
            if let Some(v) = value {
                headers.push((*name, (*v).to_owned()));
            }
        }
        self.send("/api/v1/agent/traces/chunks", &headers, encoded.compressed)
            .await
    }

    fn chunk_rows(&self) -> Result<usize, Box<dyn Error>> {
        Ok(self.state.store().list_trace_chunks(None)?.len())
    }

    fn blob_count(&self) -> usize {
        walk(&self.dir.path().join("traces"))
    }
}

fn walk(dir: &std::path::Path) -> usize {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| {
                    if e.path().is_dir() {
                        walk(&e.path())
                    } else {
                        1
                    }
                })
                .sum()
        })
        .unwrap_or(0)
}

// Covers: R-HUB-1
#[tokio::test]
async fn chunks_for_tools_outside_the_policy_are_discarded_with_200() -> TestResult {
    let hub = Hub::new(json!({ "tools": ["codex"] }))?;
    let secret = hub.enroll().await?;
    let (status, body) = hub.upload(&secret, &[], CLAUDE_TRACE).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["collection_policy"]["tools"], json!(["codex"]));
    assert_eq!(hub.chunk_rows()?, 0);
    assert_eq!(hub.blob_count(), 0);
    Ok(())
}

// Covers: R-HUB-2
#[tokio::test]
async fn malformed_chunk_metadata_is_rejected_with_400() -> TestResult {
    let hub = Hub::new(json!({}))?;
    let secret = hub.enroll().await?;
    let upper = SOURCE_HASH.to_ascii_uppercase();
    let bad: [(&str, Option<&str>); 10] = [
        ("x-tokonomi-source-hash", Some("abc")),
        ("x-tokonomi-source-hash", Some(&upper)),
        ("x-tokonomi-tool", None),
        ("x-tokonomi-tool", Some("cursor")),
        ("x-tokonomi-session-id", None),
        ("x-tokonomi-source-hash", Some("ABC")),
        ("x-tokonomi-source-hash", None),
        ("x-tokonomi-seq", Some("one")),
        ("x-tokonomi-sha256", None),
        ("x-tokonomi-sha256", Some(&SOURCE_HASH[..63])),
    ];
    for override_header in bad {
        let (status, _) = hub
            .upload(&secret, &[override_header], CLAUDE_TRACE)
            .await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{override_header:?}");
    }
    assert_eq!(hub.chunk_rows()?, 0);
    assert_eq!(hub.blob_count(), 0);
    Ok(())
}

// Covers: R-HUB-3
#[tokio::test]
async fn valid_chunks_are_stored_deduplicated_and_conflicts_rejected() -> TestResult {
    let hub = Hub::new(json!({}))?;
    let secret = hub.enroll().await?;

    let (status, body) = hub.upload(&secret, &[], CLAUDE_TRACE).await?;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body["collection_policy"]["traces"]
            .as_bool()
            .unwrap_or(false)
    );
    let rows = hub.state.store().list_trace_chunks(None)?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].parser_version, 1);
    assert_eq!(rows[0].session_id, "s1");
    assert_eq!(hub.blob_count(), 1);

    let (again, _) = hub.upload(&secret, &[], CLAUDE_TRACE).await?;
    assert_eq!(again, StatusCode::OK);
    let (conflict, _) = hub.upload(&secret, &[], b"{\"different\":true}\n").await?;
    assert_eq!(conflict, StatusCode::CONFLICT);
    let wrong_sha = "0".repeat(64);
    let (mismatch, _) = hub
        .upload(
            &secret,
            &[
                ("x-tokonomi-seq", Some("1")),
                ("x-tokonomi-sha256", Some(&wrong_sha)),
            ],
            CLAUDE_TRACE,
        )
        .await?;
    assert_eq!(mismatch, StatusCode::BAD_REQUEST);
    assert_eq!(hub.chunk_rows()?, 1);
    Ok(())
}

// Covers: R-HUB-4
#[tokio::test]
async fn background_indexer_makes_stored_chunks_searchable() -> TestResult {
    assert_eq!(TRACE_INDEX_INTERVAL, Duration::from_secs(5));
    let hub = Hub::new(json!({}))?;
    let secret = hub.enroll().await?;
    hub.upload(&secret, &[], CLAUDE_TRACE).await?;
    let search = || {
        hub.state
            .store()
            .search_traces("zeppelin", &SearchFilter::default(), 10)
    };
    assert!(search()?.is_empty());

    hub.state.spawn_trace_indexer(Duration::from_millis(20));
    let deadline = Instant::now() + Duration::from_secs(10);
    while search()?.is_empty() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let hits = search()?;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].session_id, "s1");
    Ok(())
}

// Covers: R-HUB-5, R-HUB-6, R-HUB-7
#[tokio::test]
async fn hub_state_lists_machines_reindexes_and_deletes_traces() -> TestResult {
    let hub = Hub::new(json!({}))?;
    let secret = hub.enroll().await?;
    hub.upload(&secret, &[], CLAUDE_TRACE).await?;
    let local = hub.state.local_machine_id().to_owned();
    let machines: Vec<_> = hub
        .state
        .list_machines()?
        .into_iter()
        .filter(|m| m.machine_id != local)
        .collect();
    assert_eq!(machines.len(), 1);
    assert_eq!(machines[0].hostname, "box");
    assert_eq!(machines[0].revoked_at_us, None);

    let report = hub.state.reindex_traces()?;
    assert_eq!((report.indexed, report.skipped), (1, 0));
    let hits = hub
        .state
        .store()
        .search_traces("zeppelin", &SearchFilter::default(), 10)?;
    assert_eq!(hits.len(), 1);

    let deleted = hub
        .state
        .delete_traces(&tokonomi_hub::TraceDeletion::Machine {
            machine_id: machines[0].machine_id.clone(),
        })?;
    assert_eq!(deleted.chunks_deleted, 1);
    assert_eq!(hub.chunk_rows()?, 0);
    Ok(())
}
