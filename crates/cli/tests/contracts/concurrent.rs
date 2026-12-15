use super::*;
use serde_json::json;
use std::fs;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Instant;
use tokonomi_core::blob::{BlobError, ChunkBlobStore, LocalFsBlobStore};
use tokonomi_store::TokonomiStore;

type TestResult = Result<(), Box<dyn std::error::Error>>;
const LIMIT: Duration = Duration::from_secs(5);

#[derive(Debug)]
struct BlockFirstWrite {
    disk: LocalFsBlobStore,
    writes: Mutex<Vec<String>>,
    entered: Mutex<Option<Sender<String>>>,
    release: Mutex<Receiver<()>>,
}

impl BlockFirstWrite {
    fn new(root: &Path) -> (Arc<Self>, Receiver<String>, Sender<()>) {
        let (entered, waiting) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        (
            Arc::new(Self {
                disk: LocalFsBlobStore::new(root),
                writes: Mutex::default(),
                entered: Mutex::new(Some(entered)),
                release: Mutex::new(gate),
            }),
            waiting,
            release,
        )
    }
}

impl ChunkBlobStore for BlockFirstWrite {
    fn put(&self, key: &str, bytes: &[u8]) -> Result<(), BlobError> {
        let first = self
            .entered
            .lock()
            .map_err(|_| std::io::Error::other("write gate poisoned"))?
            .take();
        if let Some(signal) = first {
            signal.send(key.to_owned()).map_err(std::io::Error::other)?;
            self.release
                .lock()
                .map_err(|_| std::io::Error::other("release gate poisoned"))?
                .recv_timeout(LIMIT * 2)
                .map_err(std::io::Error::other)?;
        }
        self.disk.put(key, bytes)?;
        self.writes
            .lock()
            .map_err(|_| std::io::Error::other("write log poisoned"))?
            .push(key.to_owned());
        Ok(())
    }
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, BlobError> {
        self.disk.get(key)
    }
    fn delete(&self, key: &str) -> Result<(), BlobError> {
        self.disk.delete(key)
    }
    fn exists(&self, key: &str) -> Result<bool, BlobError> {
        self.disk.exists(key)
    }
}

fn wait_until(mut ready: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + LIMIT;
    while !ready() {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    true
}

// Covers: R-PASS-1, R-PASS-2, R-AGNT-24, R-PROG-1
#[test]
fn once_delivers_usage_and_reports_progress_while_capture_is_blocked_then_joins() -> TestResult {
    let fx = Fixture::new()?;
    fx.enroll()?;
    let store = TokonomiStore::open(&fx.dir.path().join("tokonomi.sqlite"))?;
    let (archive, waiting, release) = BlockFirstWrite::new(fx.dir.path());
    let recorder = Recorder {
        policy: POLICY_CLAUDE_ONLY,
        ..Recorder::default()
    };
    let args = fx.args("run", &["--once"]);
    let transport = recorder.clone();
    let worker = std::thread::spawn(move || {
        tokonomi_cli::agent_cmd::run_agent_with_archive(
            &args,
            &|| Box::new(transport.clone()),
            tokonomi_agent::watcher::ShutdownSignal::new(),
            archive,
        )
        .map_err(|err| err.to_string())
    });
    waiting.recv_timeout(LIMIT)?;
    let sent = wait_until(|| {
        store.list_sessions(None).is_ok_and(|s| s.len() == 2)
            && recorder
                .urls
                .lock()
                .is_ok_and(|urls| urls.iter().any(|u| u.ends_with("/ingest")))
    });
    let sessions = store.list_sessions(None)?;
    let bodies = recorder.bodies.lock().map_err(|e| e.to_string())?.clone();
    let still_running = !worker.is_finished();
    release.send(())?;
    let summary = worker.join().map_err(|_| "agent panicked")??;
    assert!(
        sent && still_running,
        "usage must sync before capture is released"
    );
    assert_eq!(sessions.len(), 2);
    assert!(sessions.iter().any(|s| s.session_id == "s1"
        && s.tokens.input_tokens == 1000
        && s.tokens.output_tokens == 200));
    assert!(summary.contains("uploaded 1 trace chunks"), "{summary}");
    assert_eq!(store.list_trace_chunks(None)?.len(), 1);
    assert!(
        bodies
            .iter()
            .filter_map(|b| serde_json::from_str::<Value>(b).ok())
            .any(|body| {
                let tool = &body["progress"]["tools"]["claude_code"];
                tool["usage"]["total"] == 1
                    && tool["capture"] == json!({"processed":0,"total":1})
                    && tool["usage_sync"].is_string()
                    && tool["trace_sync"].is_string()
                    && !body["progress"].to_string().contains("repo")
            }),
        "{bodies:?}"
    );
    Ok(())
}

// Covers: R-PASS-1, R-PASS-2, R-PASS-5, R-HUB-9, R-LFT-7, R-PROG-4, R-PROG-5
#[cfg(feature = "hub")]
#[path = "../../../hub/tests/contracts/dashboard.rs"]
mod dashboard;

#[cfg(feature = "hub")]
#[tokio::test]
async fn embedded_collector_reloads_during_blocked_capture_and_discards_excluded_work() -> TestResult
{
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use tokonomi_agent::watcher::ShutdownSignal;
    use tokonomi_hub::{HubState, SystemClock};
    use tower::ServiceExt;
    let fx = Fixture::new()?;
    let db = fx.dir.path().join("tokonomi.sqlite");
    let mut cfg = json!({"db_path":db,"watcher":{"rescan_interval_secs":1},
        "sources":{"claude_code":{"projects_dirs":[fx.dir.path().join("claude")]},
        "codex":{"enabled":false},"antigravity":{"enabled":false}}});
    fs::write(&fx.config, cfg.to_string())?;
    let hub = HubState::open(&db, Arc::new(SystemClock), Arc::new(Mutex::new(Vec::new())))?
        .with_config(&fx.config)?;
    let reader = TokonomiStore::open(&db)?;
    let (archive, waiting, release) = BlockFirstWrite::new(fx.dir.path());
    let stop = ShutdownSignal::new();
    let shutdown = stop.clone();
    let path = fx.config.clone();
    let state = hub.clone();
    let worker = std::thread::spawn(move || {
        tokonomi_cli::agent_cmd::collect_local_with_archive(path, db, shutdown, archive, state)
            .map_err(|e| e.to_string())
    });
    let result: Result<_, Box<dyn std::error::Error>> = async {
        let key = waiting.recv_timeout(LIMIT)?;
        if !wait_until(|| reader.list_sessions(None).is_ok_and(|s| s.len() == 1)) {
            return Err("usage blocked by capture".into());
        }
        let response = tokonomi_hub::router(hub.clone())
            .oneshot(
                dashboard::authorize(&hub, Request::get("/api/v1/progress").body(Body::empty())?)
                    .await?,
            )
            .await?;
        let body: Value =
            serde_json::from_slice(&response.into_body().collect().await?.to_bytes())?;
        let second = fx.dir.path().join("next/proj/s2.jsonl");
        fs::create_dir_all(second.parent().ok_or("parent")?)?;
        fs::write(
            &second,
            CLAUDE_LINE
                .replace("s1", "s2")
                .replace("r1", "r2")
                .replace("m1", "m2"),
        )?;
        fs::File::open(&second)?.set_modified(SystemTime::UNIX_EPOCH)?;
        cfg["sources"]["claude_code"]["projects_dirs"] =
            json!([fx.dir.path().join("claude"), fx.dir.path().join("next")]);
        cfg["capture"] = json!({"traces":false});
        fs::write(&fx.config, cfg.to_string())?;
        if !wait_until(|| reader.list_sessions(None).is_ok_and(|s| s.len() == 2)) {
            return Err("new revision did not take effect while capture blocked".into());
        }
        Ok((key, body))
    }
    .await;
    let _ = release.send(());
    stop.trigger();
    worker.join().map_err(|_| "embedded collector panicked")??;
    let (key, body) = result?;
    let local = &body["machines"][0];
    assert_eq!(local["machine_id"], hub.local_machine_id());
    assert!(local["updated_at_us"].is_i64());
    let tool = &local["tools"]["claude_code"];
    assert_eq!(tool["usage"], json!({"processed":1,"total":1}));
    assert_eq!(tool["capture"], json!({"processed":0,"total":1}));
    assert!(tool.get("usage_sync").is_none() && tool.get("trace_sync").is_none());
    assert_eq!(tool["indexing"], "idle");
    assert!(!fx.dir.path().join(key).exists());
    assert!(reader.list_trace_chunks(None)?.is_empty());
    for file in ["claude/proj/s1.jsonl", "next/proj/s2.jsonl"] {
        let path = fx.dir.path().join(file);
        let cursor = reader.get_trace_cursor(&path.to_string_lossy())?;
        assert!(cursor.is_none_or(|c| c.next_seq == 0 && c.byte_offset == 0));
    }
    Ok(())
}

fn claude_sources(fx: &Fixture) -> tokonomi_agent::config::SourcesConfig {
    tokonomi_agent::config::SourcesConfig::from([(
        tokonomi_core::model::Tool::ClaudeCode,
        vec![fx.dir.path().join("claude")],
    )])
}

fn second_log(fx: &Fixture) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let path = fx.dir.path().join("claude/proj/s2.jsonl");
    fs::write(
        &path,
        CLAUDE_LINE
            .replace("s1", "s2")
            .replace("r1", "r2")
            .replace("m1", "m2"),
    )?;
    fs::File::open(&path)?.set_modified(SystemTime::UNIX_EPOCH)?;
    Ok(path)
}

fn assert_no_staged_transcript(root: &Path, original: &Path) -> TestResult {
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        if path.is_dir() {
            assert_no_staged_transcript(&path, original)?;
        } else if path != original
            && !path.extension().is_some_and(|ext| {
                ext == "zst" && path.components().any(|c| c.as_os_str() == "traces")
            })
        {
            let bytes = fs::read(&path)?;
            let content = tokonomi_core::trace::decode_chunk(&bytes).unwrap_or(bytes);
            let canary = b"transcript-only-canary";
            assert!(
                !content.windows(canary.len()).any(|w| w == canary),
                "staged transcript in {path:?}"
            );
        }
    }
    Ok(())
}

// Covers: R-PASS-1, R-PASS-2, R-PASS-3, R-LFT-5, INV-3
#[test]
fn shared_collector_commits_both_sources_before_a_blocked_archive_write_returns() -> TestResult {
    use tokonomi_agent::scanner::Collector;
    let fx = Fixture::new()?;
    let log = fx.dir.path().join("claude/proj/s1.jsonl");
    let prompt =
        r#"{"type":"user","sessionId":"s1","message":{"content":"transcript-only-canary"}}"#;
    fs::write(&log, format!("{prompt}\n{CLAUDE_LINE}"))?;
    fs::File::open(&log)?.set_modified(SystemTime::UNIX_EPOCH)?;
    second_log(&fx)?;
    let db = fx.dir.path().join("tokonomi.sqlite");
    let reader = TokonomiStore::open(&db)?;
    let sources = claude_sources(&fx);
    let (archive, waiting, release) = BlockFirstWrite::new(fx.dir.path());
    let worker = std::thread::spawn(move || -> Result<_, tokonomi_store::StoreError> {
        let mut store = TokonomiStore::open(&db)?;
        Collector::new(&store)?.scan_and_capture(
            &mut store,
            &sources,
            None,
            archive.as_ref(),
            &tokonomi_integrations::config::default_capture(),
        )
    });
    waiting.recv_timeout(LIMIT)?;
    let visible = wait_until(|| {
        reader
            .list_local_unsynced_events(3)
            .is_ok_and(|e| e.len() == 2)
    });
    let sessions = reader.list_sessions(None)?;
    let staging = assert_no_staged_transcript(fx.dir.path(), &log);
    release.send(())?;
    worker.join().map_err(|_| "collector panicked")??;
    staging?;
    assert!(visible, "usage blocked on archive I/O");
    assert_eq!(sessions.len(), 2);
    assert!(sessions.iter().all(|s| s.event_count == 1
        && s.tokens.input_tokens == 1000
        && s.tokens.output_tokens == 200));
    Ok(())
}

// Covers: R-PASS-3, R-PASS-7, R-LFT-12, R-STOR-8
#[test]
fn failed_first_blob_does_not_skip_siblings_and_reopen_retries_only_missing_capture() -> TestResult
{
    use tokonomi_agent::scanner::Collector;
    use tokonomi_core::trace::decode_chunk;
    let fx = Fixture::new()?;
    second_log(&fx)?;
    let sources = claude_sources(&fx);
    let db = fx.dir.path().join("tokonomi.sqlite");
    let (archive, waiting, release) = BlockFirstWrite::new(fx.dir.path());
    // A disconnected channel makes only the first put return an I/O error.
    drop(release);
    let policy = tokonomi_integrations::config::default_capture();
    let mut store = TokonomiStore::open(&db)?;
    Collector::new(&store)?.scan_and_capture(
        &mut store,
        &sources,
        None,
        archive.as_ref(),
        &policy,
    )?;
    let failed_key = waiting.recv_timeout(LIMIT)?;
    let events = store.list_local_unsynced_events(3)?;
    assert_eq!(events.len(), 2);
    let saved = store.list_trace_chunks(None)?;
    assert_eq!(saved.len(), 1);
    assert!(!archive.exists(&failed_key)?);
    drop(store);
    let mut reopened = TokonomiStore::open(&db)?;
    for _ in 0..2 {
        Collector::new(&reopened)?.scan_and_capture(
            &mut reopened,
            &sources,
            None,
            archive.as_ref(),
            &policy,
        )?;
        assert_eq!(reopened.list_local_unsynced_events(3)?, events);
        let chunks = reopened.list_trace_chunks(None)?;
        assert_eq!(chunks.len(), 2);
        assert!(chunks.contains(&saved[0]) && archive.exists(&failed_key)?);
        for chunk in chunks {
            assert_eq!(chunk.seq, 0);
            let log = fx
                .dir
                .path()
                .join(format!("claude/proj/{}.jsonl", chunk.session_id));
            assert_eq!(
                decode_chunk(&archive.get(&chunk.blob_key)?.ok_or("missing chunk")?)?,
                fs::read(log)?
            );
        }
    }
    Ok(())
}

// Covers: R-PASS-3, R-STOR-8, R-AGNT-24
#[test]
fn either_pass_can_resume_alone_and_matches_uninterrupted_collection() -> TestResult {
    use tokonomi_agent::{scanner::scan_into_store, trace_capturer::TraceCapturer};
    use tokonomi_core::{model::Tool, trace::decode_chunk};
    let mut reference = None;
    for first in ["neither", "usage", "capture"] {
        let fx = Fixture::new()?;
        let db = fx.dir.path().join("tokonomi.sqlite");
        let log = fx.dir.path().join("claude/proj/s1.jsonl");
        let archive = LocalFsBlobStore::new(fx.dir.path());
        let mut store = TokonomiStore::open(&db)?;
        if first == "usage" {
            scan_into_store(&mut store, &claude_sources(&fx))?;
            assert!(store.get_trace_cursor(&log.to_string_lossy())?.is_none());
        } else if first == "capture" {
            TraceCapturer::new().capture_jsonl_file(
                &mut store,
                &archive,
                &tokonomi_integrations::config::default_capture(),
                Tool::ClaudeCode,
                &log,
                Some("/nonexistent/work/repo"),
                jiff::Timestamp::now(),
            )?;
            assert!(store.get_source_cursor(&log.to_string_lossy())?.is_none());
            assert_eq!(store.list_trace_chunks(None)?.len(), 1);
        }
        drop(store);
        for _ in 0..2 {
            fx.run(&Recorder::default(), "run", &["--once"])?;
            let store = TokonomiStore::open(&db)?;
            let events = store.list_local_unsynced_events(3)?;
            let sessions = store.list_sessions(None)?;
            let chunks = store.list_trace_chunks(None)?;
            assert_eq!((events.len(), sessions.len(), chunks.len()), (2, 2, 1));
            let totals: Vec<_> = sessions
                .iter()
                .map(|s| (s.session_id.clone(), s.event_count, s.tokens))
                .collect();
            let bytes = decode_chunk(&archive.get(&chunks[0].blob_key)?.ok_or("missing chunk")?)?;
            assert_eq!(bytes, CLAUDE_LINE.as_bytes());
            let observed = (events, totals, bytes);
            assert_eq!(&observed, reference.get_or_insert_with(|| observed.clone()));
        }
    }
    Ok(())
}

// Covers: R-PASS-4, R-LFT-14, R-ST-3, R-STOR-9
#[test]
fn vanished_or_rotated_unflushed_tail_is_reported_without_losing_usage() -> TestResult {
    let mut missing = vec![];
    for replace in [false, true] {
        let fx = Fixture::new()?;
        let db = fx.dir.path().join("tokonomi.sqlite");
        let log = fx.dir.path().join("claude/proj/s1.jsonl");
        fs::File::open(&log)?.set_modified(SystemTime::now())?;
        fx.run(&Recorder::default(), "run", &["--once"])?;
        let store = TokonomiStore::open(&db)?;
        assert_eq!(store.list_sessions(None)?.len(), 2);
        assert!(store.list_trace_chunks(None)?.is_empty());
        fs::rename(&log, fx.dir.path().join("rotated"))?;
        let second = second_log(&fx)?;
        if replace {
            fs::rename(second, &log)?;
        }
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_tokonomi"))
            .env("HOME", fx.dir.path())
            .arg("agent")
            .args(fx.args("run", &["--once"]))
            .output()?;
        let diagnostic = String::from_utf8(output.stderr)?.to_lowercase();
        assert!(output.status.success(), "{diagnostic}");
        let sessions = store.list_sessions(None)?;
        assert_eq!(sessions.len(), 3);
        assert!(
            sessions
                .iter()
                .any(|s| s.session_id == "s1" && s.tokens.input_tokens == 1000)
        );
        let chunks = store.list_trace_chunks(None)?;
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].session_id, "s2");
        if !diagnostic
            .lines()
            .any(|l| l.contains("claude") && l.contains("trace") && l.contains("unavailable"))
        {
            missing.push((replace, diagnostic));
        }
    }
    assert!(
        missing.is_empty(),
        "expected unavailable Trace diagnostics (replacement, stderr): {missing:?}"
    );
    Ok(())
}

// Covers: R-PROG-1, R-PROG-3, R-SYNC-3
#[test]
fn reconnect_reports_unchanged_sources_even_with_capture_and_both_uploads_off() -> TestResult {
    let fx = Fixture::new()?;
    let mut config: Value = serde_json::from_slice(&fs::read(&fx.config)?)?;
    let db_dir = fx.dir.path().join("databases");
    fs::create_dir(&db_dir)?;
    fs::write(db_dir.join("broken.db"), b"unreadable database")?;
    config["sources"]["antigravity"] = json!({"conversations_dirs":[db_dir]});
    config["capture"] = json!({"traces":false});
    config["sync"] = json!({"usage":false,"traces":false});
    fs::write(&fx.config, config.to_string())?;
    fx.run(&Recorder::default(), "run", &["--once"])?;
    fx.enroll()?;
    let rec = Recorder {
        policy: POLICY_CLAUDE_ONLY,
        ..Recorder::default()
    };
    fx.run(&rec, "run", &["--once"])?;
    let bodies = rec.bodies.lock().map_err(|e| e.to_string())?;
    assert!(
        rec.urls
            .lock()
            .map_err(|e| e.to_string())?
            .iter()
            .all(|u| u.ends_with("/heartbeat"))
    );
    let body: Value = serde_json::from_str(bodies.last().ok_or("no heartbeat")?)?;
    for tool in ["claude_code", "codex", "antigravity"] {
        assert_eq!(
            body["progress"]["tools"][tool],
            json!({
                "usage":{"processed":1,"total":1},
                "capture":{"processed":0,"total":0},
                "usage_sync":"disabled","trace_sync":"disabled"
            })
        );
    }
    Ok(())
}

#[derive(Clone)]
struct DelayedUpload {
    recorder: Recorder,
    entered: Sender<()>,
    release: Arc<Mutex<Receiver<()>>>,
}

impl HubTransport for DelayedUpload {
    fn post(&self, url: &str, bearer: Option<&str>, body: &str) -> Result<HubResponse, String> {
        self.recorder.post(url, bearer, body)
    }
    fn post_bytes(
        &self,
        _url: &str,
        _bearer: Option<&str>,
        _headers: &[(&str, String)],
        _body: &[u8],
    ) -> Result<HubResponse, String> {
        self.entered.send(()).map_err(|e| e.to_string())?;
        self.release
            .lock()
            .map_err(|e| e.to_string())?
            .recv_timeout(LIMIT * 2)
            .map_err(|e| e.to_string())?;
        Err("injected upload failure".into())
    }
}

// Covers: R-PASS-2, R-LFT-15, R-LFT-16
#[test]
fn live_agent_delivers_new_usage_while_earlier_trace_upload_is_blocked() -> TestResult {
    use tokonomi_agent::watcher::ShutdownSignal;
    let fx = Fixture::new()?;
    fx.enroll()?;
    let mut config: Value = serde_json::from_slice(&fs::read(&fx.config)?)?;
    config["watcher"] = json!({"rescan_interval_secs":1});
    fs::write(&fx.config, config.to_string())?;
    let reader = TokonomiStore::open(&fx.dir.path().join("tokonomi.sqlite"))?;
    let recorder = Recorder {
        policy: POLICY_CLAUDE_ONLY,
        ..Recorder::default()
    };
    let (entered, waiting) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let transport = DelayedUpload {
        recorder: recorder.clone(),
        entered,
        release: Arc::new(Mutex::new(gate)),
    };
    let stop = ShutdownSignal::new();
    let shutdown = stop.clone();
    let args = fx.args("run", &[]);
    let archive = Arc::new(LocalFsBlobStore::new(fx.dir.path()));
    let worker = std::thread::spawn(move || {
        tokonomi_cli::agent_cmd::run_agent_with_archive(
            &args,
            &|| Box::new(transport.clone()),
            shutdown,
            archive,
        )
        .map_err(|e| e.to_string())
    });
    let result: TestResult = (|| {
        waiting.recv_timeout(LIMIT)?;
        second_log(&fx)?;
        if !wait_until(|| {
            recorder.bodies.lock().is_ok_and(|bodies| {
                bodies.iter().any(|b| {
                    serde_json::from_str::<Value>(b).is_ok_and(|v| {
                        v["events"]
                            .as_array()
                            .is_some_and(|events| events.iter().any(|e| e["session_id"] == "s2"))
                    })
                })
            })
        }) {
            return Err("no new usage delivered during blocked upload".into());
        }
        Ok(())
    })();
    let _ = release.send(());
    drop(release);
    stop.trigger();
    worker.join().map_err(|_| "agent panicked")??;
    result?;
    assert!(
        reader
            .list_local_unsynced_chunks(10)?
            .iter()
            .any(|chunk| chunk.session_id == "s1")
    );
    Ok(())
}

// Covers: R-DISC-6 R-PASS-1
#[test]
fn watcher_interleaves_new_capture_with_pending_history_and_resumes_the_backlog() -> TestResult {
    use tokonomi_agent::watcher::ShutdownSignal;
    let fx = Fixture::new()?;
    second_log(&fx)?;
    let mut config: Value = serde_json::from_slice(&fs::read(&fx.config)?)?;
    config["sources"]["codex"] = json!({"enabled":false});
    // FSEvents reports the canonical /private/var path for macOS temporary directories.
    config["sources"]["claude_code"]["projects_dirs"] =
        json!([fx.dir.path().join("claude").canonicalize()?]);
    fs::write(&fx.config, config.to_string())?;
    let reader = TokonomiStore::open(&fx.dir.path().join("tokonomi.sqlite"))?;
    let (archive, waiting, release) = BlockFirstWrite::new(fx.dir.path());
    let writer = Arc::clone(&archive);
    let stop = ShutdownSignal::new();
    let shutdown = stop.clone();
    let args = fx.args("run", &[]);
    let worker = std::thread::spawn(move || {
        tokonomi_cli::agent_cmd::run_agent_with_archive(
            &args,
            &|| Box::new(Recorder::default()),
            shutdown,
            writer,
        )
        .map_err(|e| e.to_string())
    });
    let result: TestResult = (|| {
        waiting.recv_timeout(LIMIT)?;
        let path = fx.dir.path().join("claude/proj/s3.jsonl");
        fs::write(
            &path,
            CLAUDE_LINE
                .replace("s1", "s3")
                .replace("m1", "m3")
                .replace("r1", "r3"),
        )?;
        fs::File::open(&path)?.set_modified(SystemTime::UNIX_EPOCH)?;
        // A committed event proves the watcher has debounced and dispatched this change.
        if !wait_until(|| {
            reader
                .list_sessions(None)
                .is_ok_and(|rows| rows.iter().any(|r| r.session_id == "s3"))
        }) {
            return Err("live usage did not reach the store during historical capture".into());
        }
        release.send(())?;
        if !wait_until(|| {
            reader
                .list_trace_chunks(None)
                .is_ok_and(|rows| rows.len() == 3)
        }) {
            return Err("capture did not finish both live and historical sources".into());
        }
        Ok(())
    })();
    drop(release);
    stop.trigger();
    worker.join().map_err(|_| "agent panicked")??;
    result?;
    let chunks = reader.list_trace_chunks(None)?;
    let keys = archive.writes.lock().map_err(|_| "write log poisoned")?;
    let sessions: Vec<_> = keys
        .iter()
        .filter_map(|key| {
            chunks
                .iter()
                .find(|c| c.blob_key == *key)
                .map(|c| c.session_id.as_str())
        })
        .collect();
    assert_eq!(sessions, ["s1", "s3", "s2"]);
    Ok(())
}
