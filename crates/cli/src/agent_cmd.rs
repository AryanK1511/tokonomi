use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use tokonomi_agent::auth::{HubClient, HubTransport, default_credentials_path, load_credentials};
use tokonomi_agent::lifecycle::collect_agent_status;
use tokonomi_agent::project::{ProjectResolver, SessionProjectTracker};
use tokonomi_agent::service::{ServiceInstaller, ServicePlatform, ServiceSpec};
use tokonomi_agent::syncer::{EventSyncer, SyncOutcome, SystemJitterRng};
use tokonomi_agent::trace_shipper::{TraceShipper, extract_jsonl_source_metadata, session_id_for};
use tokonomi_agent::watcher::{
    LiveWatcher, NotifyWatchBackend, RescanReason, ShutdownSignal, SystemWatcherClock,
};
use tokonomi_core::model::Tool;
use tokonomi_core::parsers::codex::is_codex_archived_path;
use tokonomi_store::store::{LocalStore, QueryFilter};

use crate::cli::{CliError, next_value};
use crate::config::{
    LocalConfig, SourcesConfig, default_config_path, default_db_path, filter_sources_by_policy,
    home_dir, load_config, resolve_effective_sources,
};
use crate::scanner::{collect_files_with_ext, scan_paths, scan_sources};
use crate::watcher::plan_watch_directories;

pub type TransportFactory<'a> = &'a dyn Fn() -> Box<dyn HubTransport>;

#[derive(Debug, Default)]
struct AgentArgs {
    config_path: Option<PathBuf>,
    credentials_path: Option<PathBuf>,
    once: bool,
    json: bool,
    allow_insecure_http: bool,
}

fn parse_agent_args(command: &str, args: &[String], flags: &[&str]) -> Result<AgentArgs, CliError> {
    let mut parsed = AgentArgs::default();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let flag = arg.as_str();
        if !flags.contains(&flag) {
            return Err(CliError::Args(format!(
                "unknown argument for `tokonomi agent {command}`: {flag}"
            )));
        }
        match flag {
            "--config" => parsed.config_path = Some(PathBuf::from(next_value(&mut it, flag)?)),
            "--credentials" => {
                parsed.credentials_path = Some(PathBuf::from(next_value(&mut it, flag)?));
            }
            "--once" => parsed.once = true,
            "--json" => parsed.json = true,
            _ => parsed.allow_insecure_http = true,
        }
    }
    Ok(parsed)
}

struct AgentEnv {
    config: LocalConfig,
    sources: SourcesConfig,
    db_path: PathBuf,
    credentials_path: PathBuf,
}

pub(crate) fn agent_sources(config: &LocalConfig, explicit_config: bool) -> SourcesConfig {
    resolve_effective_sources(
        &config.sources,
        !explicit_config && config.sources == SourcesConfig::default(),
    )
}

fn load_env(args: &AgentArgs) -> Result<AgentEnv, CliError> {
    let config = load_config(args.config_path.as_deref(), &default_config_path())?;
    Ok(AgentEnv {
        sources: agent_sources(&config, args.config_path.is_some()),
        db_path: config.db_path.clone().unwrap_or_else(default_db_path),
        credentials_path: args
            .credentials_path
            .clone()
            .unwrap_or_else(default_credentials_path),
        config,
    })
}

struct AgentRunContext {
    store: LocalStore,
    sources: SourcesConfig,
    client: Option<HubClient>,
    syncer: EventSyncer,
    shipper: TraceShipper,
    resolver: ProjectResolver,
    tracker: SessionProjectTracker,
    sleep: Box<dyn FnMut(Duration)>,
    events_synced: u64,
    chunks_uploaded: u64,
}

impl AgentRunContext {
    fn sync(&mut self) {
        let Some(client) = self.client.as_mut() else {
            return;
        };
        let (resolver, tracker) = (&mut self.resolver, &mut self.tracker);
        let outcome = self.syncer.drain_once(
            &mut self.store,
            client,
            |event| {
                tracker.resolve_for_session(
                    &event.session_id,
                    event.parent_session_id.as_deref(),
                    event.project.as_deref().map(Path::new),
                    resolver,
                )
            },
            Instant::now(),
            Timestamp::now(),
            &mut SystemJitterRng,
        );
        if let Ok(SyncOutcome::Synced { events_synced, .. }) = outcome {
            self.events_synced += events_synced;
        }
    }

    fn scan_sources(&self) -> SourcesConfig {
        match self.client.as_ref().and_then(HubClient::policy) {
            Some(policy) => filter_sources_by_policy(&self.sources, policy),
            None => self.sources.clone(),
        }
    }

    fn hydrate_tracker(&mut self) {
        if let Ok(events) = self.store.query_events(&QueryFilter::default()) {
            for event in &events {
                if self.tracker.get(&event.session_id).is_none() {
                    let _ = self.tracker.resolve_for_session(
                        &event.session_id,
                        event.parent_session_id.as_deref(),
                        event.project.as_deref().map(Path::new),
                        &mut self.resolver,
                    );
                }
            }
        }
    }

    fn resolve_jsonl_project(&mut self, tool: Tool, path: &Path) -> Option<String> {
        let session_id = session_id_for(tool, path);
        if let Some(project) = self.tracker.get(&session_id) {
            return Some(project.to_owned());
        }
        let meta = extract_jsonl_source_metadata(tool, path);
        let parent = meta
            .parent_session_id
            .as_deref()
            .or(meta.session_id.as_deref());
        if let Some(project) = self.tracker.resolve_for_session(
            &session_id,
            parent,
            meta.cwd.as_deref().map(Path::new),
            &mut self.resolver,
        ) {
            return Some(project);
        }
        if let Some(ref sid) = meta.session_id {
            if let Some(project) = self.tracker.get(sid) {
                let owned = project.to_owned();
                self.tracker
                    .record_session_project(&session_id, owned.clone());
                return Some(owned);
            }
        }
        None
    }

    fn ship(&mut self, backfill: bool) {
        let Some(policy) = self.client.as_ref().and_then(HubClient::policy).cloned() else {
            return;
        };
        self.hydrate_tracker();
        let sources = filter_sources_by_policy(&self.sources, &policy);
        let now = Timestamp::now();
        let mut jsonl = Vec::new();
        for (tool, dir) in [
            (Tool::ClaudeCode, &sources.claude_projects_dir),
            (Tool::Codex, &sources.codex_sessions_dir),
        ] {
            for path in dir.iter().flat_map(|d| collect_files_with_ext(d, "jsonl")) {
                if !is_codex_archived_path(&path) {
                    jsonl.push((tool, path));
                }
            }
        }
        for (tool, path) in jsonl {
            let project = self.resolve_jsonl_project(tool, &path);
            let Some(client) = self.client.as_mut() else {
                return;
            };
            if let Ok(out) = self.shipper.ship_jsonl_file_for_project(
                &mut self.store,
                client,
                tool,
                &path,
                project.as_deref(),
                backfill,
                now,
                &mut self.sleep,
            ) {
                self.chunks_uploaded += out.chunks_uploaded;
            }
            if client.is_stopped() {
                return;
            }
        }
        for dir in &sources.antigravity_dirs {
            for db in collect_files_with_ext(dir, "db") {
                if db
                    .file_name()
                    .is_some_and(|n| n == "conversation_summaries.db")
                {
                    continue;
                }
                let session_id = session_id_for(Tool::Antigravity, &db);
                let project = self.tracker.get(&session_id).map(str::to_owned);
                let Some(client) = self.client.as_mut() else {
                    return;
                };
                if let Ok(out) = self.shipper.ship_antigravity_db_for_project(
                    &mut self.store,
                    client,
                    &db,
                    project.as_deref(),
                    backfill,
                    now,
                    &mut self.sleep,
                ) {
                    self.chunks_uploaded += out.chunks_uploaded;
                }
                if client.is_stopped() {
                    return;
                }
            }
        }
    }

    fn handle_reason(&mut self, reason: &RescanReason) -> Result<u64, CliError> {
        if self.client.as_ref().is_some_and(|c| c.policy().is_none()) {
            self.sync();
        }
        let sources = self.scan_sources();
        let stats = match reason {
            RescanReason::FsEvents(paths) => scan_paths(&mut self.store, &sources, paths)?,
            _ => scan_sources(&mut self.store, &sources)?,
        };
        self.sync();
        self.ship(matches!(reason, RescanReason::Startup));
        Ok(stats.events_upserted)
    }
}

fn run_agent_run(args: &[String], transport: TransportFactory<'_>) -> Result<String, CliError> {
    let a = parse_agent_args(
        "run",
        args,
        &[
            "--config",
            "--credentials",
            "--once",
            "--allow-insecure-http",
        ],
    )?;
    let env = load_env(&a)?;
    let client = if env.credentials_path.exists() {
        Some(HubClient::new(
            load_credentials(&env.credentials_path)?,
            transport(),
            a.allow_insecure_http,
        )?)
    } else {
        None
    };
    let plan = plan_watch_directories(&env.sources);
    let mut ctx = AgentRunContext {
        store: LocalStore::open(&env.db_path)?,
        sources: env.sources.clone(),
        client,
        syncer: EventSyncer::new(),
        shipper: TraceShipper::new(Instant::now()),
        resolver: ProjectResolver::new(home_dir()),
        tracker: SessionProjectTracker::new(),
        sleep: Box::new(std::thread::sleep),
        events_synced: 0,
        chunks_uploaded: 0,
    };

    if a.once {
        let scanned = ctx.handle_reason(&RescanReason::Startup)?;
        return Ok(format!(
            "Scanned {scanned} events; synced {} events; uploaded {} trace chunks; watching {} directories ({} missing)\n",
            ctx.events_synced,
            ctx.chunks_uploaded,
            plan.watched.len(),
            plan.missing.len()
        ));
    }

    let backend = NotifyWatchBackend::new().map_err(|e| CliError::Args(e.to_string()))?;
    let mut watcher = LiveWatcher::new(
        backend,
        SystemWatcherClock,
        env.sources,
        env.config.watcher,
        Duration::from_millis(50),
    );
    let shutdown = ShutdownSignal::new();
    shutdown
        .register_os_signals()
        .map_err(|e| CliError::Args(e.to_string()))?;
    let report = watcher
        .run(&shutdown, |reason| {
            let _ = ctx.handle_reason(&reason);
        })
        .map_err(|e| CliError::Args(e.to_string()))?;
    Ok(format!(
        "Agent stopped after {} startup, {} periodic, {} wake, {} fs scans\n",
        report.startup_scans,
        report.periodic_scans,
        report.wake_jump_scans,
        report.fs_event_batches
    ))
}

fn run_agent_status(args: &[String]) -> Result<String, CliError> {
    let a = parse_agent_args("status", args, &["--config", "--credentials", "--json"])?;
    let env = load_env(&a)?;
    let report = collect_agent_status(&env.sources, &env.db_path, &env.credentials_path)
        .map_err(|e| CliError::Args(e.to_string()))?;
    if a.json {
        return serde_json::to_string_pretty(&report).map_err(|e| CliError::Args(e.to_string()));
    }
    let mut out = String::from("Tokonomi Agent Status\n");
    match (&report.machine_id, &report.credentials_error) {
        (Some(id), _) => {
            let hub = report.hub_url.as_deref().unwrap_or_default();
            let _ = writeln!(out, "Enrollment: enrolled (machine_id={id}, hub_url={hub})");
        }
        (None, Some(err)) => {
            let _ = writeln!(out, "Enrollment: error ({err})");
        }
        (None, None) => out.push_str("Enrollment: not enrolled\n"),
    }
    let q = report.queue;
    let _ = writeln!(
        out,
        "Queue: {} total ({} synced, {} unsynced)",
        q.total_events, q.synced_events, q.unsynced_events
    );
    let _ = writeln!(
        out,
        "Directories: {} watched, {} missing",
        report.watched_directories.len(),
        report.missing_directories.len()
    );
    Ok(out)
}

fn run_agent_resync(args: &[String]) -> Result<String, CliError> {
    let a = parse_agent_args("resync", args, &["--config"])?;
    let env = load_env(&a)?;
    let reset = LocalStore::open(&env.db_path)?.reset_sync_state()?;
    Ok(format!("Reset sync state for {reset} events\n"))
}

fn run_agent_install_service(
    args: &[String],
    installer: &dyn ServiceInstaller,
    platform: Option<ServicePlatform>,
) -> Result<String, CliError> {
    let a = parse_agent_args("install-service", args, &["--config", "--credentials"])?;
    let platform = platform.ok_or_else(|| {
        CliError::Args("background service installation is unsupported on this platform".to_owned())
    })?;
    let credentials_path = a.credentials_path.unwrap_or_else(default_credentials_path);
    let spec = ServiceSpec {
        binary_path: std::env::current_exe().unwrap_or_else(|_| PathBuf::from("tokonomi")),
        config_path: a.config_path,
        credentials_path: Some(credentials_path),
        log_dir: home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".local/state/tokonomi/logs"),
    };
    let path = installer
        .install(platform, &spec)
        .map_err(|e| CliError::Args(e.to_string()))?;
    Ok(format!("Installed agent service at {}\n", path.display()))
}

pub(crate) fn run_agent_subcommand(
    command: &str,
    args: &[String],
    transport: TransportFactory<'_>,
    installer: &dyn ServiceInstaller,
) -> Option<Result<String, CliError>> {
    Some(match command {
        "run" => run_agent_run(args, transport),
        "status" => run_agent_status(args),
        "resync" => run_agent_resync(args),
        "install-service" => run_agent_install_service(args, installer, ServicePlatform::current()),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokonomi_agent::auth::{AgentEndpoint, Credentials, HubResponse};

    struct AcceptAll;

    impl HubTransport for AcceptAll {
        fn post(&self, _u: &str, _b: Option<&str>, _j: &str) -> Result<HubResponse, String> {
            Ok(HubResponse {
                status: 200,
                body: r#"{"collection_policy":{"traces":true,"tools":["claude_code","codex","antigravity"],"exclude_projects":[],"exclude_trace_projects":[],"redaction":{"enabled":true,"extra_patterns":[]}}}"#.to_owned(),
            })
        }

        fn post_bytes(
            &self,
            url: &str,
            bearer: Option<&str>,
            _h: &[(&str, String)],
            _b: &[u8],
        ) -> Result<HubResponse, String> {
            self.post(url, bearer, "")
        }
    }

    fn context(sources: SourcesConfig) -> Result<AgentRunContext, Box<dyn std::error::Error>> {
        let creds = Credentials {
            hub_url: "https://hub.example.com".to_owned(),
            machine_id: "m".to_owned(),
            machine_secret: "tks_1".to_owned(),
        };
        let mut client = HubClient::new(creds, Box::new(AcceptAll), false)?;
        client.post(AgentEndpoint::Heartbeat, "{}")?;
        Ok(AgentRunContext {
            store: LocalStore::open_in_memory()?,
            sources,
            client: Some(client),
            syncer: EventSyncer::new(),
            shipper: TraceShipper::new(Instant::now()),
            resolver: ProjectResolver::new(None),
            tracker: SessionProjectTracker::new(),
            sleep: Box::new(|_| {}),
            events_synced: 0,
            chunks_uploaded: 0,
        })
    }

    #[test]
    fn parse_agent_args_reads_known_flags_and_rejects_others() -> Result<(), CliError> {
        let args: Vec<String> = ["--once", "--json", "--allow-insecure-http", "--config", "c"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        let all = ["--once", "--json", "--allow-insecure-http", "--config"];
        let parsed = parse_agent_args("run", &args, &all)?;
        assert!(parsed.once && parsed.json && parsed.allow_insecure_http);
        assert_eq!(parsed.config_path, Some(PathBuf::from("c")));
        assert!(!parse_agent_args("run", &[], &all)?.once);
        assert!(parse_agent_args("run", &args, &["--once"]).is_err());
        Ok(())
    }

    #[test]
    fn agent_sources_default_antigravity_only_for_implicit_default_config() {
        let default_cfg = LocalConfig::default();
        assert_eq!(
            agent_sources(&default_cfg, false),
            resolve_effective_sources(&SourcesConfig::default(), true)
        );
        assert_eq!(
            agent_sources(&default_cfg, true),
            resolve_effective_sources(&SourcesConfig::default(), false)
        );
        let custom = LocalConfig {
            sources: SourcesConfig {
                claude_projects_dir: Some(PathBuf::from("/c")),
                ..SourcesConfig::default()
            },
            ..LocalConfig::default()
        };
        assert_eq!(
            agent_sources(&custom, false),
            resolve_effective_sources(&custom.sources, false)
        );
        if home_dir().is_some() {
            assert_ne!(
                agent_sources(&default_cfg, false),
                agent_sources(&default_cfg, true)
            );
        }
    }

    #[test]
    fn ship_counts_antigravity_chunks_and_skips_summary_dbs()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::TempDir::new()?;
        for name in ["x.db", "conversation_summaries.db"] {
            let conn = rusqlite::Connection::open(dir.path().join(name))?;
            conn.execute_batch(
                "CREATE TABLE steps (idx INTEGER PRIMARY KEY, data BLOB);
                 INSERT INTO steps VALUES (1, x'0801');",
            )?;
        }
        let mut ctx = context(SourcesConfig {
            antigravity_dirs: vec![dir.path().to_path_buf()],
            ..SourcesConfig::default()
        })?;
        ctx.ship(false);
        assert_eq!(ctx.chunks_uploaded, 1);
        let key = |n: &str| dir.path().join(n).to_string_lossy().into_owned();
        assert!(ctx.store.get_trace_cursor(&key("x.db"))?.is_some());
        assert!(
            ctx.store
                .get_trace_cursor(&key("conversation_summaries.db"))?
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn fs_events_scan_only_the_given_paths() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::TempDir::new()?;
        let proj = dir.path().join("proj");
        std::fs::create_dir_all(&proj)?;
        std::fs::write(
            proj.join("s1.jsonl"),
            concat!(
                r#"{"type":"assistant","sessionId":"s1","isSidechain":false,"requestId":"r1","timestamp":"2026-12-09T10:00:00Z","message":{"id":"m1","role":"assistant","model":"claude-opus-5-5","usage":{"input_tokens":10,"output_tokens":2}}}"#,
                "\n"
            ),
        )?;
        let mut ctx = context(SourcesConfig {
            claude_projects_dir: Some(dir.path().to_path_buf()),
            ..SourcesConfig::default()
        })?;
        assert_eq!(ctx.handle_reason(&RescanReason::FsEvents(Vec::new()))?, 0);
        assert_eq!(ctx.store.count_events()?, 0);
        assert_eq!(ctx.handle_reason(&RescanReason::Periodic)?, 1);
        assert_eq!(ctx.events_synced, 1);
        Ok(())
    }

    #[test]
    fn ship_blocks_codex_and_antigravity_sources_for_trace_excluded_projects()
    -> Result<(), Box<dyn std::error::Error>> {
        struct ExcludePolicy;
        impl HubTransport for ExcludePolicy {
            fn post(&self, _u: &str, _b: Option<&str>, _j: &str) -> Result<HubResponse, String> {
                Ok(HubResponse {
                    status: 200,
                    body: r#"{"collection_policy":{"traces":true,"tools":["claude_code","codex","antigravity"],"exclude_projects":[],"exclude_trace_projects":["/blocked/codex","/blocked/ag"],"redaction":{"enabled":true,"extra_patterns":[]}}}"#.to_owned(),
                })
            }
            fn post_bytes(
                &self,
                url: &str,
                bearer: Option<&str>,
                _h: &[(&str, String)],
                _b: &[u8],
            ) -> Result<HubResponse, String> {
                self.post(url, bearer, "")
            }
        }

        let dir = tempfile::TempDir::new()?;
        let codex_dir = dir.path().join("codex");
        let ag_dir = dir.path().join("ag");
        std::fs::create_dir_all(&codex_dir)?;
        std::fs::create_dir_all(&ag_dir)?;

        let codex_file = codex_dir
            .join("rollout-2026-12-09T10-00-00-0199a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b.jsonl");
        std::fs::write(
            &codex_file,
            "{\"type\":\"session_meta\",\"payload\":{\"id\":\"0199a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b\",\"cwd\":\"/blocked/codex\"}}\n",
        )?;
        let hour_ago = std::time::SystemTime::now() - Duration::from_secs(3_600);
        std::fs::File::options()
            .write(true)
            .open(&codex_file)?
            .set_modified(hour_ago)?;

        let ag_db = ag_dir.join("ag-sess.db");
        let conn = rusqlite::Connection::open(&ag_db)?;
        conn.execute_batch(
            "CREATE TABLE steps (idx INTEGER PRIMARY KEY, data BLOB);
             INSERT INTO steps VALUES (1, x'0801');",
        )?;
        drop(conn);

        let creds = Credentials {
            hub_url: "https://hub.example.com".to_owned(),
            machine_id: "m".to_owned(),
            machine_secret: "tks_1".to_owned(),
        };
        let mut client = HubClient::new(creds, Box::new(ExcludePolicy), false)?;
        client.post(AgentEndpoint::Heartbeat, "{}")?;

        let mut store = LocalStore::open_in_memory()?;
        store.upsert_event(&tokonomi_core::model::UsageEvent {
            event_id: "ag-e1".to_owned(),
            tool: Tool::Antigravity,
            model: "gemini".to_owned(),
            session_id: "ag-sess".to_owned(),
            is_subagent: false,
            subagent_id: None,
            timestamp: Timestamp::UNIX_EPOCH,
            tokens: tokonomi_core::model::TokenCounts {
                input_tokens: 10,
                ..tokonomi_core::model::TokenCounts::default()
            },
            project: Some("/blocked/ag".to_owned()),
            parent_session_id: None,
        })?;
        // Mark synced so tracker only learns it via hydrate_tracker().
        store.mark_synced(&["ag-e1".to_owned()], Timestamp::UNIX_EPOCH)?;

        let mut ctx = AgentRunContext {
            store,
            sources: SourcesConfig {
                claude_projects_dir: None,
                codex_sessions_dir: Some(codex_dir),
                antigravity_dirs: vec![ag_dir],
            },
            client: Some(client),
            syncer: EventSyncer::new(),
            shipper: TraceShipper::new(Instant::now()),
            resolver: ProjectResolver::new(None),
            tracker: SessionProjectTracker::new(),
            sleep: Box::new(|_| {}),
            events_synced: 0,
            chunks_uploaded: 0,
        };
        ctx.ship(false);
        assert_eq!(ctx.chunks_uploaded, 0);
        assert!(
            ctx.store
                .get_trace_cursor(&codex_file.to_string_lossy())?
                .is_none()
        );
        assert!(
            ctx.store
                .get_trace_cursor(&ag_db.to_string_lossy())?
                .is_none()
        );
        Ok(())
    }
}
