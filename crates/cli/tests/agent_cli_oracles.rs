use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use jiff::Timestamp;
use tempfile::TempDir;
use tokonomi_agent::credentials::{Credentials, load_credentials, save_credentials};
use tokonomi_agent::policy::{AgentState, CollectionPolicy, save_agent_state};
use tokonomi_agent::service::{
    LAUNCHD_LABEL, SYSTEMD_UNIT_NAME, ServiceError, ServiceInstaller, ServicePlatform, ServiceSpec,
    default_service_path, render_launchd_plist, render_systemd_unit,
};
use tokonomi_agent::transport::{ENROLL_PATH, HubResponse, HubTransport, TransportError};
use tokonomi_cli::cli::run_cli_with_deps;
use tokonomi_cli::pricing_cache::{CatalogFetcher, FetchOutcome};
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent, compute_event_id};
use tokonomi_store::store::{LocalStore, SourceCursor};

struct NoopFetcher;

impl CatalogFetcher for NoopFetcher {
    fn fetch(&self, _url: &str, _etag: Option<&str>, _timeout: Duration) -> FetchOutcome {
        FetchOutcome::Failed("offline".to_owned())
    }
}

struct MockEnrollTransport {
    responses: Mutex<VecDeque<Result<HubResponse, TransportError>>>,
    calls: Mutex<Vec<(String, serde_json::Value)>>,
}

impl MockEnrollTransport {
    fn new(responses: Vec<Result<HubResponse, TransportError>>) -> Self {
        Self {
            responses: Mutex::new(VecDeque::from(responses)),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<(String, serde_json::Value)> {
        self.calls.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

impl HubTransport for MockEnrollTransport {
    fn post_json(
        &self,
        url: &str,
        _bearer: Option<&str>,
        json_body: &[u8],
    ) -> Result<HubResponse, TransportError> {
        let parsed: serde_json::Value = serde_json::from_slice(json_body).unwrap_or_default();
        if let Ok(mut calls) = self.calls.lock() {
            calls.push((url.to_owned(), parsed));
        }
        self.responses
            .lock()
            .ok()
            .and_then(|mut q| q.pop_front())
            .unwrap_or_else(|| {
                Ok(HubResponse {
                    status: 500,
                    body: b"empty mock".to_vec(),
                })
            })
    }

    fn post_binary(
        &self,
        _url: &str,
        _bearer: Option<&str>,
        _content_type: &str,
        _headers: &[(&str, &str)],
        _body: &[u8],
    ) -> Result<HubResponse, TransportError> {
        Ok(HubResponse {
            status: 200,
            body: b"{}".to_vec(),
        })
    }
}

struct MockServiceInstaller {
    installed: Mutex<Vec<(ServicePlatform, ServiceSpec)>>,
}

impl MockServiceInstaller {
    fn new() -> Self {
        Self {
            installed: Mutex::new(Vec::new()),
        }
    }

    fn installed(&self) -> Vec<(ServicePlatform, ServiceSpec)> {
        self.installed.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

impl ServiceInstaller for MockServiceInstaller {
    fn install(
        &self,
        platform: ServicePlatform,
        spec: &ServiceSpec,
    ) -> Result<PathBuf, ServiceError> {
        if let Ok(mut g) = self.installed.lock() {
            g.push((platform, spec.clone()));
        }
        Ok(default_service_path(platform, Path::new("/tmp/home")))
    }
}

// Covers: R-AGNT-26
#[test]
fn tokonomi_join_enrolls_writes_0600_credentials_handles_no_service_and_guards_errors()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let cache_dir = dir.path().join("cache");
    let creds_path = dir.path().join("credentials.json");
    let state_path = dir.path().join("agent-state.json");
    let cfg_path = dir.path().join("config.json");
    std::fs::write(&cfg_path, "{}")?;

    let now = Timestamp::from_second(1_796_800_000).unwrap_or(Timestamp::UNIX_EPOCH);

    // 1. Insecure non-loopback HTTP rejected before issuing any HTTP request
    let t_insecure = MockEnrollTransport::new(vec![]);
    let installer = MockServiceInstaller::new();
    let err = run_cli_with_deps(
        [
            "tokonomi",
            "join",
            "http://hub.example.com",
            "--token",
            "tkj_0123456789abcdef",
            "--config",
            &cfg_path.to_string_lossy(),
            "--credentials",
            &creds_path.to_string_lossy(),
            "--state",
            &state_path.to_string_lossy(),
        ],
        &cache_dir,
        &NoopFetcher,
        &t_insecure,
        &installer,
        now,
    );
    assert!(err.is_err());
    assert!(t_insecure.calls().is_empty());
    assert!(!creds_path.exists());

    // 2. Successful join with --no-service writes 0600 credentials and skips service install
    let t_ok = MockEnrollTransport::new(vec![Ok(HubResponse {
        status: 201,
        body: br#"{"machine_id":"m_laptop1","machine_secret":"tks_secret_xyz123"}"#.to_vec(),
    })]);
    let installer_nosvc = MockServiceInstaller::new();
    let msg = run_cli_with_deps(
        [
            "tokonomi",
            "join",
            "https://hub.tokonomi.sh",
            "--token",
            "tkj_validtoken123456",
            "--no-service",
            "--hostname",
            "dev-macbook",
            "--config",
            &cfg_path.to_string_lossy(),
            "--credentials",
            &creds_path.to_string_lossy(),
            "--state",
            &state_path.to_string_lossy(),
        ],
        &cache_dir,
        &NoopFetcher,
        &t_ok,
        &installer_nosvc,
        now,
    )?;
    assert!(msg.contains("m_laptop1"));
    assert!(installer_nosvc.installed().is_empty());
    let calls = t_ok.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, format!("https://hub.tokonomi.sh{ENROLL_PATH}"));
    assert_eq!(calls[0].1["join_token"], "tkj_validtoken123456");
    assert_eq!(calls[0].1["hostname"], "dev-macbook");

    let saved = load_credentials(&creds_path)?;
    assert_eq!(saved.machine_id, "m_laptop1");
    assert_eq!(saved.machine_secret, "tks_secret_xyz123");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&creds_path)?.permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    // 3. Re-running without --force fails without sending a request or mutating credentials
    let before_bytes = std::fs::read(&creds_path)?;
    let t_dup = MockEnrollTransport::new(vec![]);
    let dup_err = run_cli_with_deps(
        [
            "tokonomi",
            "join",
            "https://hub.tokonomi.sh",
            "--token",
            "tkj_secondtoken",
            "--config",
            &cfg_path.to_string_lossy(),
            "--credentials",
            &creds_path.to_string_lossy(),
            "--state",
            &state_path.to_string_lossy(),
        ],
        &cache_dir,
        &NoopFetcher,
        &t_dup,
        &installer_nosvc,
        now,
    );
    assert!(dup_err.is_err());
    assert!(t_dup.calls().is_empty());
    assert_eq!(std::fs::read(&creds_path)?, before_bytes);

    // 4. Failed enroll with --force leaves existing credentials byte-for-byte unchanged
    let t_fail = MockEnrollTransport::new(vec![Ok(HubResponse {
        status: 401,
        body: b"expired token".to_vec(),
    })]);
    let fail_err = run_cli_with_deps(
        [
            "tokonomi",
            "join",
            "https://hub.tokonomi.sh",
            "--token",
            "tkj_expired",
            "--force",
            "--config",
            &cfg_path.to_string_lossy(),
            "--credentials",
            &creds_path.to_string_lossy(),
            "--state",
            &state_path.to_string_lossy(),
        ],
        &cache_dir,
        &NoopFetcher,
        &t_fail,
        &installer_nosvc,
        now,
    );
    assert!(fail_err.is_err());
    assert_eq!(std::fs::read(&creds_path)?, before_bytes);

    // 5. Join without --no-service invokes ServiceInstaller
    let t_svc = MockEnrollTransport::new(vec![Ok(HubResponse {
        status: 201,
        body: br#"{"machine_id":"m_laptop2","machine_secret":"tks_secret_new"}"#.to_vec(),
    })]);
    let installer_svc = MockServiceInstaller::new();
    let _ = run_cli_with_deps(
        [
            "tokonomi",
            "join",
            "https://hub.tokonomi.sh",
            "--token",
            "tkj_withservice",
            "--force",
            "--config",
            &cfg_path.to_string_lossy(),
            "--credentials",
            &creds_path.to_string_lossy(),
            "--state",
            &state_path.to_string_lossy(),
        ],
        &cache_dir,
        &NoopFetcher,
        &t_svc,
        &installer_svc,
        now,
    )?;
    if ServicePlatform::current().is_some() {
        assert_eq!(installer_svc.installed().len(), 1);
    }
    Ok(())
}

// Covers: R-AGNT-27
#[test]
fn service_templates_generate_valid_launchd_plist_and_systemd_user_unit() {
    let spec = ServiceSpec {
        binary_path: PathBuf::from("/usr/local/bin/tokonomi"),
        config_path: Some(PathBuf::from("/Users/alice/.config/tokonomi/config.json")),
        credentials_path: Some(PathBuf::from(
            "/Users/alice/.config/tokonomi/credentials.json",
        )),
        log_dir: PathBuf::from("/Users/alice/.local/state/tokonomi/logs"),
    };

    let plist = render_launchd_plist(&spec);
    assert!(plist.contains("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
    assert!(plist.contains(LAUNCHD_LABEL));
    assert!(plist.contains("<string>/usr/local/bin/tokonomi</string>"));
    assert!(plist.contains("<string>agent</string>"));
    assert!(plist.contains("<string>run</string>"));
    assert!(plist.contains("<key>RunAtLoad</key>"));
    assert!(plist.contains("<key>KeepAlive</key>"));

    let unit = render_systemd_unit(&spec);
    assert!(unit.contains("[Unit]"));
    assert!(unit.contains("[Service]"));
    assert!(unit.contains("ExecStart=/usr/local/bin/tokonomi agent run"));
    assert!(unit.contains("Restart=on-failure"));
    assert!(unit.contains("[Install]"));
    assert!(unit.contains("WantedBy=default.target"));

    let home = Path::new("/home/alice");
    assert_eq!(
        default_service_path(ServicePlatform::MacOsLaunchd, home),
        PathBuf::from(format!(
            "/home/alice/Library/LaunchAgents/{LAUNCHD_LABEL}.plist"
        ))
    );
    assert_eq!(
        default_service_path(ServicePlatform::LinuxSystemdUser, home),
        PathBuf::from(format!(
            "/home/alice/.config/systemd/user/{SYSTEMD_UNIT_NAME}"
        ))
    );
}

// Covers: R-AGNT-28, R-AGNT-29
#[test]
fn tokonomi_agent_status_and_resync_report_queue_and_reset_synced_at()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let cache_dir = dir.path().join("cache");
    let db_path = dir.path().join("tokonomi.sqlite");
    let creds_path = dir.path().join("credentials.json");
    let state_path = dir.path().join("agent-state.json");
    let claude_dir = dir.path().join("claude_existing");
    let codex_dir = dir.path().join("codex_missing");
    std::fs::create_dir_all(&claude_dir)?;

    let cfg_path = dir.path().join("config.json");
    let cfg_json = serde_json::json!({
        "db_path": db_path,
        "credentials_path": creds_path,
        "state_path": state_path,
        "sources": {
            "claude_projects_dir": claude_dir,
            "codex_sessions_dir": codex_dir,
            "antigravity_dirs": []
        }
    });
    std::fs::write(&cfg_path, serde_json::to_string_pretty(&cfg_json)?)?;

    save_credentials(
        &creds_path,
        &Credentials {
            hub_url: "https://hub.tokonomi.sh".to_owned(),
            machine_id: "m_status_1".to_owned(),
            machine_secret: "tks_status_secret".to_owned(),
        },
    )?;

    let policy = CollectionPolicy {
        extra_patterns: vec!["SECRET_[0-9]+".to_owned()],
        ..CollectionPolicy::default()
    };
    save_agent_state(
        &state_path,
        &AgentState {
            collection_policy: policy,
            ..AgentState::default()
        },
    )?;

    let now = Timestamp::from_second(1_796_800_000).unwrap_or(Timestamp::UNIX_EPOCH);
    {
        let mut store = LocalStore::open(&db_path)?;
        let ev1 = UsageEvent {
            event_id: compute_event_id(Tool::ClaudeCode, "s1", "k1"),
            tool: Tool::ClaudeCode,
            model: "claude-opus-5-5".to_owned(),
            session_id: "s1".to_owned(),
            is_subagent: false,
            subagent_id: None,
            timestamp: now,
            tokens: TokenCounts {
                input_tokens: 1_000,
                output_tokens: 200,
                ..TokenCounts::default()
            },
        };
        let ev2 = UsageEvent {
            event_id: compute_event_id(Tool::Codex, "s2", "k2"),
            tool: Tool::Codex,
            model: "gpt-5.2-codex".to_owned(),
            session_id: "s2".to_owned(),
            is_subagent: false,
            subagent_id: None,
            timestamp: now,
            tokens: TokenCounts {
                input_tokens: 500,
                output_tokens: 100,
                ..TokenCounts::default()
            },
        };
        let cursor = SourceCursor {
            source_path: "/logs/s1.jsonl".to_owned(),
            file_id: Some("1:2".to_owned()),
            byte_offset: 128,
            last_row_idx: None,
            checkpoint_json: None,
        };
        store.commit_scan_batch(&[ev1.clone(), ev2], &cursor)?;
        store.mark_synced(&[ev1.event_id], now)?;
    }

    let transport = MockEnrollTransport::new(vec![]);
    let installer = MockServiceInstaller::new();

    // Status --json
    let status_json = run_cli_with_deps(
        [
            "tokonomi",
            "agent",
            "status",
            "--config",
            &cfg_path.to_string_lossy(),
            "--json",
        ],
        &cache_dir,
        &NoopFetcher,
        &transport,
        &installer,
        now,
    )?;
    let parsed: serde_json::Value = serde_json::from_str(&status_json)?;
    assert_eq!(parsed["enrolled"], true);
    assert_eq!(parsed["machine_id"], "m_status_1");
    assert_eq!(parsed["queue"]["total_events"], 2);
    assert_eq!(parsed["queue"]["synced_events"], 1);
    assert_eq!(parsed["queue"]["unsynced_events"], 1);
    assert_eq!(parsed["collection_policy"]["traces_enabled"], true);
    assert_eq!(
        parsed["watched_directories"].as_array().map(Vec::len),
        Some(1)
    );
    assert_eq!(
        parsed["missing_directories"].as_array().map(Vec::len),
        Some(1)
    );

    // Resync resets synced_at = NULL on all rows while preserving tokens & cursors
    let resync_out = run_cli_with_deps(
        [
            "tokonomi",
            "agent",
            "resync",
            "--config",
            &cfg_path.to_string_lossy(),
        ],
        &cache_dir,
        &NoopFetcher,
        &transport,
        &installer,
        now,
    )?;
    assert!(resync_out.contains("2"));

    let store = LocalStore::open(&db_path)?;
    assert_eq!(store.count_events()?, 2);
    assert_eq!(store.fetch_unsent_batch(10)?.len(), 2);
    let cursor = store
        .get_cursor("/logs/s1.jsonl")?
        .ok_or("missing cursor")?;
    assert_eq!(cursor.byte_offset, 128);

    // Status text output reflects 0 synced / 2 unsynced
    let status_text = run_cli_with_deps(
        [
            "tokonomi",
            "agent",
            "status",
            "--config",
            &cfg_path.to_string_lossy(),
        ],
        &cache_dir,
        &NoopFetcher,
        &transport,
        &installer,
        now,
    )?;
    assert!(status_text.contains("m_status_1"));
    assert!(status_text.contains("0 synced, 2 unsynced"));
    Ok(())
}
