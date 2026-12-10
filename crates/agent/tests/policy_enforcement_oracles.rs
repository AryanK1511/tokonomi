mod common;

use std::path::PathBuf;
use std::time::Instant;

use common::{Recorder, Request, client};
use jiff::Timestamp;
use rusqlite::Connection;
use serde_json::Value;
use tempfile::TempDir;
use tokonomi_agent::auth::{EnrollOptions, enroll};
use tokonomi_agent::service::{
    HUB_LAUNCHD_LABEL, HUB_SYSTEMD_UNIT_NAME, HubServiceSpec, OsServiceInstaller, ServiceInstaller,
    ServicePlatform, default_hub_service_path, render_hub_launchd_plist, render_hub_systemd_unit,
};
use tokonomi_agent::syncer::{EventSyncer, JitterRng, SyncOutcome};
use tokonomi_agent::trace_shipper::TraceShipper;
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent};
use tokonomi_store::store::LocalStore;

const POLICY_EXCLUDE_SECRET: &str = r#"{"collection_policy":{"traces":true,"tools":["claude_code","codex","antigravity"],"exclude_projects":["github.com/acme/secret","github.com/blocked/*"],"exclude_trace_projects":["github.com/acme/no-traces"],"redaction":{"enabled":true,"extra_patterns":[]}}}"#;

struct FixedRng(u64);

impl JitterRng for FixedRng {
    fn next_u64(&mut self) -> u64 {
        self.0
    }
}

fn event_with_project(tool: Tool, seq: u64, project: Option<&str>) -> UsageEvent {
    UsageEvent {
        event_id: format!("{}-{seq:05}", tool.as_str()),
        tool,
        model: "claude-opus-5-5".to_owned(),
        session_id: format!("sess-{seq}"),
        is_subagent: false,
        subagent_id: None,
        timestamp: Timestamp::from_second(1_796_800_000 + i64::try_from(seq).unwrap_or(0))
            .unwrap_or(Timestamp::UNIX_EPOCH),
        tokens: TokenCounts {
            input_tokens: 10 + seq,
            output_tokens: 5,
            ..TokenCounts::default()
        },
        project: project.map(str::to_owned),
        parent_session_id: None,
    }
}

fn ingested(body: &[u8]) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
    let parsed: Value = serde_json::from_slice(body)?;
    Ok(parsed["events"].as_array().cloned().unwrap_or_default())
}

fn chunk_uploads(recorder: &Recorder) -> Vec<Request> {
    recorder
        .requests()
        .into_iter()
        .filter(|r| r.url.ends_with("/api/v1/agent/traces/chunks"))
        .collect()
}

fn ingest_requests(recorder: &Recorder) -> Vec<Request> {
    recorder
        .requests()
        .into_iter()
        .filter(|r| r.url.ends_with("/api/v1/agent/ingest"))
        .collect()
}

// Covers: R-POL-3
#[test]
fn syncer_excludes_disallowed_projects_keeps_them_unsynced_and_sends_no_empty_ingest()
-> Result<(), Box<dyn std::error::Error>> {
    let mut store = LocalStore::open_in_memory()?;
    store.upsert_event(&event_with_project(
        Tool::ClaudeCode,
        1,
        Some("/work/secret"),
    ))?;
    store.upsert_event(&event_with_project(
        Tool::ClaudeCode,
        2,
        Some("/work/blocked-repo"),
    ))?;

    // Only excluded events in store -> heartbeat only, zero ingest requests, Idle outcome.
    let recorder = Recorder::new(vec![Ok((200, POLICY_EXCLUDE_SECRET))]);
    let mut hub = client(&recorder)?;
    let mut syncer = EventSyncer::new();
    let outcome = syncer.drain_once(
        &mut store,
        &mut hub,
        |ev| match ev.project.as_deref() {
            Some("/work/secret") => Some("github.com/acme/secret".to_owned()),
            Some("/work/blocked-repo") => Some("github.com/blocked/sub".to_owned()),
            _ => None,
        },
        Instant::now(),
        Timestamp::from_second(1_796_900_000)?,
        &mut FixedRng(0),
    )?;
    assert_eq!(outcome, SyncOutcome::Idle);
    assert!(ingest_requests(&recorder).is_empty());
    assert_eq!(store.count_events()?, 2);
    assert_eq!(store.fetch_unsent_batch(10)?.len(), 2);

    // Add an allowed event and a trace-only-excluded event -> both sync; excluded stay unsynced.
    store.upsert_event(&event_with_project(
        Tool::ClaudeCode,
        3,
        Some("/work/public"),
    ))?;
    store.upsert_event(&event_with_project(
        Tool::ClaudeCode,
        4,
        Some("/work/no-traces"),
    ))?;
    store.upsert_event(&event_with_project(Tool::ClaudeCode, 5, None))?;

    let outcome2 = syncer.drain_once(
        &mut store,
        &mut hub,
        |ev| match ev.project.as_deref() {
            Some("/work/secret") => Some("github.com/acme/secret".to_owned()),
            Some("/work/blocked-repo") => Some("github.com/blocked/sub".to_owned()),
            Some("/work/public") => Some("github.com/acme/public".to_owned()),
            Some("/work/no-traces") => Some("github.com/acme/no-traces".to_owned()),
            _ => None,
        },
        Instant::now(),
        Timestamp::from_second(1_796_900_001)?,
        &mut FixedRng(0),
    )?;
    assert_eq!(
        outcome2,
        SyncOutcome::Synced {
            batches_sent: 1,
            events_synced: 3
        }
    );
    let ingests = ingest_requests(&recorder);
    assert_eq!(ingests.len(), 1);
    let sent = ingested(&ingests[0].body)?;
    let ids: Vec<&str> = sent.iter().filter_map(|e| e["event_id"].as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "claude_code-00003",
            "claude_code-00004",
            "claude_code-00005"
        ]
    );

    // Excluded rows remain in LocalStore with synced_at = NULL.
    assert_eq!(store.count_events()?, 5);
    let remaining = store.fetch_unsent_batch(10)?;
    assert_eq!(remaining.len(), 2);
    assert_eq!(remaining[0].event_id, "claude_code-00001");
    assert_eq!(remaining[1].event_id, "claude_code-00002");
    Ok(())
}

// Covers: R-POL-4
#[test]
fn syncer_pages_past_more_than_500_excluded_unsent_rows_without_stalling()
-> Result<(), Box<dyn std::error::Error>> {
    let mut store = LocalStore::open_in_memory()?;

    // 550 excluded events at the front of the queue.
    for seq in 0..550 {
        store.upsert_event(&event_with_project(
            Tool::ClaudeCode,
            seq,
            Some("github.com/acme/secret"),
        ))?;
    }
    // 520 allowed events after them (requires 2 ingest batches of 500 + 20).
    for seq in 550..1070 {
        store.upsert_event(&event_with_project(
            Tool::ClaudeCode,
            seq,
            Some("github.com/acme/public"),
        ))?;
    }

    let recorder = Recorder::new(vec![
        Ok((200, POLICY_EXCLUDE_SECRET)),
        Ok((200, "{}")),
        Ok((200, "{}")),
    ]);
    let mut hub = client(&recorder)?;
    let mut syncer = EventSyncer::new();
    let outcome = syncer.drain_once(
        &mut store,
        &mut hub,
        |ev| ev.project.clone(),
        Instant::now(),
        Timestamp::from_second(1_796_900_000)?,
        &mut FixedRng(0),
    )?;

    assert_eq!(
        outcome,
        SyncOutcome::Synced {
            batches_sent: 2,
            events_synced: 520,
        }
    );
    let ingests = ingest_requests(&recorder);
    assert_eq!(ingests.len(), 2);
    let b1 = ingested(&ingests[0].body)?;
    let b2 = ingested(&ingests[1].body)?;
    assert_eq!(b1.len(), 500);
    assert_eq!(b2.len(), 20);
    assert_eq!(b1[0]["event_id"], "claude_code-00550");
    assert_eq!(b2[19]["event_id"], "claude_code-01069");

    // Re-running drain_once when ONLY 550 excluded rows remain must terminate cleanly with Idle.
    let second = syncer.drain_once(
        &mut store,
        &mut hub,
        |ev| ev.project.clone(),
        Instant::now(),
        Timestamp::from_second(1_796_900_010)?,
        &mut FixedRng(0),
    )?;
    assert_eq!(second, SyncOutcome::Idle);
    assert_eq!(ingest_requests(&recorder).len(), 2);
    assert_eq!(store.fetch_unsent_batch(1_000)?.len(), 550);
    Ok(())
}

// Covers: R-POL-5
#[test]
fn trace_shipper_blocks_excluded_projects_for_jsonl_and_antigravity_and_keeps_cursors()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let jsonl = dir.path().join("sess-1.jsonl");
    std::fs::write(&jsonl, "{\"type\":\"user\",\"content\":\"hello\"}\n")?;
    let db = dir.path().join("cascade-1.db");
    let conn = Connection::open(&db)?;
    conn.execute_batch(
        "CREATE TABLE steps (idx INTEGER PRIMARY KEY, data BLOB);
         INSERT INTO steps VALUES (1, x'0801');",
    )?;
    drop(conn);

    let mut store = LocalStore::open_in_memory()?;
    let recorder = Recorder::new(vec![Ok((200, POLICY_EXCLUDE_SECRET))]);
    let mut hub = client(&recorder)?;
    EventSyncer::new().drain_once(
        &mut store,
        &mut hub,
        |_| None,
        Instant::now(),
        Timestamp::UNIX_EPOCH,
        &mut FixedRng(0),
    )?;

    let mut shipper = TraceShipper::new(Instant::now());
    let later = Timestamp::now() + jiff::SignedDuration::from_hours(1);

    // Disallowed by exclude_projects and exclude_trace_projects -> zero uploads, no cursors.
    for blocked in [
        "github.com/acme/secret",
        "github.com/blocked/app",
        "github.com/acme/no-traces",
    ] {
        let out_j = shipper.ship_jsonl_file_for_project(
            &mut store,
            &mut hub,
            Tool::ClaudeCode,
            &jsonl,
            Some(blocked),
            false,
            later,
            &mut |_| {},
        )?;
        assert_eq!(out_j.chunks_uploaded, 0, "{blocked}");

        let out_a = shipper.ship_antigravity_db_for_project(
            &mut store,
            &mut hub,
            &db,
            Some(blocked),
            false,
            later,
            &mut |_| {},
        )?;
        assert_eq!(out_a.chunks_uploaded, 0, "{blocked}");
    }
    assert!(chunk_uploads(&recorder).is_empty());
    assert_eq!(store.get_trace_cursor(&jsonl.to_string_lossy())?, None);
    assert_eq!(store.get_trace_cursor(&db.to_string_lossy())?, None);

    // Allowed project ships normally for both JSONL and Antigravity.
    let ok_j = shipper.ship_jsonl_file_for_project(
        &mut store,
        &mut hub,
        Tool::ClaudeCode,
        &jsonl,
        Some("github.com/acme/public"),
        false,
        later,
        &mut |_| {},
    )?;
    assert_eq!(ok_j.chunks_uploaded, 1);

    let ok_a = shipper.ship_antigravity_db_for_project(
        &mut store,
        &mut hub,
        &db,
        Some("github.com/acme/public"),
        false,
        later,
        &mut |_| {},
    )?;
    assert_eq!(ok_a.chunks_uploaded, 1);
    assert_eq!(chunk_uploads(&recorder).len(), 2);
    assert!(store.get_trace_cursor(&jsonl.to_string_lossy())?.is_some());
    assert!(store.get_trace_cursor(&db.to_string_lossy())?.is_some());
    Ok(())
}

// Covers: R-POL-7
#[test]
fn enroll_request_includes_os_arch_and_agent_version_telemetry()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let creds_path = dir.path().join("credentials.json");
    let recorder = Recorder::new(vec![Ok((
        201,
        r#"{"machine_id":"m_123","machine_secret":"tks_abc"}"#,
    ))]);
    enroll(
        &recorder,
        &EnrollOptions {
            hub_url: "https://hub.example.com",
            join_token: "tkj_testtoken",
            hostname: "devbox",
            credentials_path: &creds_path,
            allow_insecure_http: false,
            force: false,
        },
    )?;

    let requests = recorder.requests();
    assert_eq!(requests.len(), 1);
    let body: Value = serde_json::from_slice(&requests[0].body)?;
    assert_eq!(body["join_token"], "tkj_testtoken");
    assert_eq!(body["hostname"], "devbox");
    assert_eq!(body["os"], std::env::consts::OS);
    assert_eq!(body["arch"], std::env::consts::ARCH);
    assert_eq!(body["agent_version"], env!("CARGO_PKG_VERSION"));
    Ok(())
}

// Covers: R-POL-8
#[test]
fn heartbeat_request_includes_os_arch_and_agent_version_telemetry()
-> Result<(), Box<dyn std::error::Error>> {
    let mut store = LocalStore::open_in_memory()?;
    let recorder = Recorder::new(vec![Ok((200, POLICY_EXCLUDE_SECRET))]);
    let mut hub = client(&recorder)?;
    EventSyncer::new().drain_once(
        &mut store,
        &mut hub,
        |_| None,
        Instant::now(),
        Timestamp::UNIX_EPOCH,
        &mut FixedRng(0),
    )?;

    let requests = recorder.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].url.ends_with("/api/v1/agent/heartbeat"));
    let body: Value = serde_json::from_slice(&requests[0].body)?;
    assert_eq!(body["os"], std::env::consts::OS);
    assert_eq!(body["arch"], std::env::consts::ARCH);
    assert_eq!(body["agent_version"], env!("CARGO_PKG_VERSION"));
    Ok(())
}

// Covers: R-POL-10
#[test]
fn hub_service_renders_launchd_and_systemd_units_and_installs_via_os_installer()
-> Result<(), Box<dyn std::error::Error>> {
    let home = PathBuf::from("/Users/alice");
    assert_eq!(
        default_hub_service_path(ServicePlatform::MacOsLaunchd, &home),
        home.join("Library/LaunchAgents/sh.tokonomi.hub.plist")
    );
    assert_eq!(
        default_hub_service_path(ServicePlatform::LinuxSystemdUser, &home),
        home.join(".config/systemd/user/tokonomi-hub.service")
    );

    let spec = HubServiceSpec {
        binary_path: PathBuf::from("/usr/local/bin/tokonomi"),
        config_path: Some(PathBuf::from("/etc/tokonomi/hub.json")),
        db_path: Some(PathBuf::from("/var/lib/tokonomi/hub.sqlite")),
        log_dir: PathBuf::from("/var/log/tokonomi"),
    };

    let plist = render_hub_launchd_plist(&spec);
    for needle in [
        HUB_LAUNCHD_LABEL,
        "<key>RunAtLoad</key>",
        "<key>KeepAlive</key>",
        "<string>/usr/local/bin/tokonomi</string>",
        "<string>hub</string>",
        "<string>serve</string>",
        "<string>--config</string>",
        "<string>/etc/tokonomi/hub.json</string>",
        "<string>--db</string>",
        "<string>/var/lib/tokonomi/hub.sqlite</string>",
        "hub.stdout.log",
        "hub.stderr.log",
    ] {
        assert!(plist.contains(needle), "{needle} missing from:\n{plist}");
    }

    let unit = render_hub_systemd_unit(&spec);
    for needle in [
        "ExecStart=/usr/local/bin/tokonomi hub serve --config /etc/tokonomi/hub.json --db /var/lib/tokonomi/hub.sqlite",
        "Restart=on-failure",
        "WantedBy=default.target",
    ] {
        assert!(unit.contains(needle), "{needle} missing from:\n{unit}");
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = TempDir::new()?;
        let ok_bin = dir.path().join("ok.sh");
        std::fs::write(&ok_bin, "#!/bin/sh\necho 501\nexit 0\n")?;
        std::fs::set_permissions(&ok_bin, std::fs::Permissions::from_mode(0o755))?;
        let test_home = dir.path().join("home");
        let installer = OsServiceInstaller {
            home_dir: test_home.clone(),
            launchctl_bin: ok_bin.to_string_lossy().into_owned(),
            systemctl_bin: ok_bin.to_string_lossy().into_owned(),
            id_bin: ok_bin.to_string_lossy().into_owned(),
        };
        let mut install_spec = spec;
        install_spec.log_dir = test_home.join("logs");

        let mac_path = installer.install_hub(ServicePlatform::MacOsLaunchd, &install_spec)?;
        assert_eq!(
            mac_path,
            test_home.join("Library/LaunchAgents/sh.tokonomi.hub.plist")
        );
        assert!(std::fs::read_to_string(&mac_path)?.contains(HUB_LAUNCHD_LABEL));

        let linux_path = installer.install_hub(ServicePlatform::LinuxSystemdUser, &install_spec)?;
        assert_eq!(
            linux_path,
            test_home
                .join(".config/systemd/user")
                .join(HUB_SYSTEMD_UNIT_NAME)
        );
        assert!(std::fs::read_to_string(&linux_path)?.contains("Restart=on-failure"));
    }
    Ok(())
}
