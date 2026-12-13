use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use tokonomi_agent::auth::{
    AgentAuthError, HubClient, HubTransport, default_credentials_path, load_credentials,
};
use tokonomi_agent::lifecycle::collect_agent_status;
use tokonomi_agent::live_config::{ConfigReloadOutcome, LiveConfigLoader};
use tokonomi_agent::project::{ProjectResolver, SessionProjectTracker};
use tokonomi_agent::service::{ServiceInstaller, ServicePlatform, ServiceSpec};
use tokonomi_agent::syncer::{EventSyncer, SyncOutcome, SystemJitterRng};
use tokonomi_agent::trace_capturer::TraceCapturer;
use tokonomi_agent::trace_source::{extract_jsonl_source_metadata, session_id_for};
use tokonomi_agent::trace_syncer::TraceSyncer;
use tokonomi_agent::watcher::{
    LiveWatcher, NotifyWatchBackend, RescanReason, ShutdownSignal, SystemWatcherClock,
};
use tokonomi_core::blob::LocalFsBlobStore;
use tokonomi_core::model::{Tool, UsageEvent};
use tokonomi_core::parsers::codex::is_codex_archived_path;
use tokonomi_store::error::StoreError;
use tokonomi_store::unified::TokonomiStore;

use crate::cli::{CliError, next_value, system_hostname};
use crate::config::{
    LocalConfig, SourcesConfig, default_config_path, default_db_path, home_dir, load_config,
    resolve_sources,
};
use crate::scanner::{ScanStats, collect_files_with_ext, scan_paths_with, scan_sources_with};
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
    config_path: PathBuf,
    sources: SourcesConfig,
    db_path: PathBuf,
    credentials_path: PathBuf,
}

pub(crate) fn agent_sources(config: &LocalConfig) -> SourcesConfig {
    resolve_sources(
        &config.sources,
        &home_dir().unwrap_or_else(|| PathBuf::from(".")),
    )
}

fn load_env(args: &AgentArgs) -> Result<AgentEnv, CliError> {
    let config = load_config(args.config_path.as_deref(), &default_config_path())?;
    Ok(AgentEnv {
        sources: agent_sources(&config),
        db_path: config.db_path.clone().unwrap_or_else(default_db_path),
        credentials_path: args
            .credentials_path
            .clone()
            .unwrap_or_else(default_credentials_path),
        config_path: args.config_path.clone().unwrap_or_else(default_config_path),
        config,
    })
}

/// Attributes each Usage Event and trace source to a Project at capture time, letting
/// subagent sessions without a cwd inherit their parent session's Project.
pub(crate) struct ProjectAttribution {
    resolver: ProjectResolver,
    tracker: SessionProjectTracker,
}

impl ProjectAttribution {
    pub(crate) fn new() -> Self {
        Self {
            resolver: ProjectResolver::new(home_dir()),
            tracker: SessionProjectTracker::new(),
        }
    }

    pub(crate) fn hydrate(&mut self, store: &TokonomiStore) -> Result<(), StoreError> {
        let local = store.local_machine_id()?;
        for session in store.list_sessions(Some(&local))? {
            if let (Some(project), None) = (session.project, self.tracker.get(&session.session_id))
            {
                self.tracker
                    .record_session_project(&session.session_id, project);
            }
        }
        Ok(())
    }

    pub(crate) fn attribute(&mut self, event: &mut UsageEvent) {
        let cwd = event.project.take();
        event.project = self.tracker.resolve_for_session(
            &event.session_id,
            event.parent_session_id.as_deref(),
            cwd.as_deref().map(Path::new),
            &mut self.resolver,
        );
    }

    fn jsonl_project(&mut self, tool: Tool, path: &Path) -> Option<String> {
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
        let owned = self.tracker.get(meta.session_id.as_deref()?)?.to_owned();
        self.tracker
            .record_session_project(&session_id, owned.clone());
        Some(owned)
    }
}

/// Scans `sources` into the unified store with capture-time Project attribution.
pub(crate) fn scan_into_store(
    store: &mut TokonomiStore,
    sources: &SourcesConfig,
) -> Result<ScanStats, CliError> {
    let mut attribution = ProjectAttribution::new();
    attribution.hydrate(store)?;
    Ok(scan_sources_with(store, sources, &mut |e| {
        attribution.attribute(e);
    })?)
}

struct AgentRunContext {
    store: TokonomiStore,
    blobs: LocalFsBlobStore,
    config: LiveConfigLoader,
    sources: SourcesConfig,
    client: Option<HubClient>,
    syncer: EventSyncer,
    trace_syncer: TraceSyncer,
    capturer: TraceCapturer,
    attribution: ProjectAttribution,
    hostname: String,
    sleep: Box<dyn FnMut(Duration)>,
    events_synced: u64,
    chunks_uploaded: u64,
}

impl AgentRunContext {
    fn new(
        env: &AgentEnv,
        client: Option<HubClient>,
        sleep: Box<dyn FnMut(Duration)>,
    ) -> Result<Self, CliError> {
        let store = TokonomiStore::open(&env.db_path)?;
        let config = LiveConfigLoader::load(env.config_path.clone())
            .map_err(crate::config::ConfigError::from)?;
        let mut attribution = ProjectAttribution::new();
        attribution.hydrate(&store)?;
        Ok(Self {
            blobs: LocalFsBlobStore::new(env.db_path.parent().unwrap_or(Path::new("."))),
            store,
            config,
            sources: env.sources.clone(),
            client,
            syncer: EventSyncer::new(),
            trace_syncer: TraceSyncer::new(Instant::now()),
            capturer: TraceCapturer::new(),
            attribution,
            hostname: system_hostname(),
            sleep,
            events_synced: 0,
            chunks_uploaded: 0,
        })
    }

    fn reload_config(&mut self, reason: &RescanReason) -> bool {
        match self.config.reload_if_changed() {
            ConfigReloadOutcome::Unchanged
                if self.config.revision().is_none()
                    || matches!(reason, RescanReason::FsEvents(_)) =>
            {
                return false;
            }
            ConfigReloadOutcome::RejectedKeptPrevious { error } => {
                eprintln!(
                    "warning: keeping previous config; {} is invalid: {error}",
                    self.config.path().display()
                );
                return false;
            }
            ConfigReloadOutcome::Unchanged | ConfigReloadOutcome::Reloaded { .. } => {}
        }
        self.sources = agent_sources(self.config.active());
        true
    }

    fn sync_events(&mut self) {
        let Some(client) = self.client.as_mut().filter(|c| !c.is_stopped()) else {
            return;
        };
        let config = self.config.active();
        let outcome = self.syncer.drain_once(
            &mut self.store,
            client,
            &config.capture,
            &config.sync,
            Instant::now(),
            Timestamp::now(),
            &mut SystemJitterRng,
        );
        match outcome {
            Ok(SyncOutcome::Synced { events_synced, .. }) => self.events_synced += events_synced,
            Ok(SyncOutcome::RetryScheduled { delay, reason }) => {
                eprintln!("warning: event sync failed ({reason}), retry after {delay:?}");
            }
            Ok(SyncOutcome::Revoked) => eprintln!("warning: {}", AgentAuthError::ReEnrollRequired),
            Ok(SyncOutcome::Idle | SyncOutcome::BackedOff { .. }) => {}
            Err(err) => eprintln!("warning: event sync failed: {err}"),
        }
    }

    fn sync_traces(&mut self, backfill: bool) {
        let Some(client) = self.client.as_mut().filter(|c| !c.is_stopped()) else {
            return;
        };
        let config = self.config.active();
        match self.trace_syncer.drain_once(
            &mut self.store,
            &self.blobs,
            client,
            &config.capture,
            &config.sync,
            backfill,
            Timestamp::now(),
            &mut self.sleep,
        ) {
            Ok(out) => {
                self.chunks_uploaded += out.chunks_uploaded;
                for warning in out.warnings {
                    eprintln!("warning: {warning}");
                }
                if out.stopped {
                    eprintln!("warning: {}", AgentAuthError::ReEnrollRequired);
                }
            }
            Err(err) => eprintln!("warning: trace sync failed: {err}"),
        }
    }

    fn scan_sources(&self) -> SourcesConfig {
        self.sources.clone()
    }

    fn capture_traces(&mut self, sources: &SourcesConfig) {
        let policy = self.config.active().capture.clone();
        if !policy.traces {
            return;
        }
        let now = Timestamp::now();
        for (tool, dir) in [
            (Tool::ClaudeCode, &sources.claude_projects_dirs),
            (Tool::Codex, &sources.codex_sessions_dirs),
        ] {
            for path in dir.iter().flat_map(|d| collect_files_with_ext(d, "jsonl")) {
                if is_codex_archived_path(&path) {
                    continue;
                }
                let project = self.attribution.jsonl_project(tool, &path);
                if let Err(err) = self.capturer.capture_jsonl_file(
                    &mut self.store,
                    &self.blobs,
                    &policy,
                    tool,
                    &path,
                    project.as_deref(),
                    now,
                ) {
                    eprintln!(
                        "warning: trace capture failed for {}: {err}",
                        path.display()
                    );
                }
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
                let project = self.attribution.tracker.get(&session_id).map(str::to_owned);
                if let Err(err) = self.capturer.capture_antigravity_db(
                    &mut self.store,
                    &self.blobs,
                    &policy,
                    &db,
                    project.as_deref(),
                    now,
                ) {
                    eprintln!("warning: trace capture failed for {}: {err}", db.display());
                }
            }
        }
    }

    fn record_local_activity(&mut self) {
        let now = Timestamp::now();
        let _ = self.store.update_local_machine_seen(
            &self.hostname,
            std::env::consts::OS,
            std::env::consts::ARCH,
            env!("CARGO_PKG_VERSION"),
            now.as_microsecond(),
        );
        let capture = self.config.active().capture.clone();
        if let Err(err) = self
            .capturer
            .sweep_retention(&mut self.store, &self.blobs, &capture, now)
        {
            eprintln!("warning: trace retention sweep failed: {err}");
        }
    }

    fn handle_reason(&mut self, reason: &RescanReason) -> Result<u64, CliError> {
        if self.client.as_ref().is_some_and(|c| c.policy().is_none()) {
            self.sync_events();
        }
        let sources = self.scan_sources();
        let attribution = &mut self.attribution;
        let mut hook = |e: &mut UsageEvent| attribution.attribute(e);
        let stats = match reason {
            RescanReason::FsEvents(paths) => {
                scan_paths_with(&mut self.store, &sources, paths, &mut hook)?
            }
            _ => scan_sources_with(&mut self.store, &sources, &mut hook)?,
        };
        self.record_local_activity();
        self.capture_traces(&sources);
        self.sync_events();
        self.sync_traces(matches!(reason, RescanReason::Startup));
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
    let mut ctx = AgentRunContext::new(&env, client, Box::new(std::thread::sleep))?;

    if a.once {
        ctx.reload_config(&RescanReason::Startup);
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
        env.sources.clone(),
        env.config.watcher,
        Duration::from_millis(50),
    );
    let shutdown = ShutdownSignal::new();
    shutdown
        .register_os_signals()
        .map_err(|e| CliError::Args(e.to_string()))?;
    let report = watcher
        .run_with_reload(&shutdown, |reason| {
            let refreshed = ctx.reload_config(&reason);
            if let Err(err) = ctx.handle_reason(&reason) {
                eprintln!("warning: scan pass failed: {err}");
            }
            refreshed.then(|| (ctx.sources.clone(), ctx.config.active().watcher))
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
    let report = TokonomiStore::open(&env.db_path)?.reset_local_sync_state()?;
    Ok(format!(
        "Reset sync state for {} events\n",
        report.events_reset
    ))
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

    fn accept_all_client() -> Result<HubClient, Box<dyn std::error::Error>> {
        policy_client(Box::new(AcceptAll))
    }

    fn policy_client(
        transport: Box<dyn HubTransport>,
    ) -> Result<HubClient, Box<dyn std::error::Error>> {
        let creds = Credentials {
            hub_url: "https://hub.example.com".to_owned(),
            machine_id: "m".to_owned(),
            machine_secret: "tks_1".to_owned(),
        };
        let mut client = HubClient::new(creds, transport, false)?;
        client.post(AgentEndpoint::Heartbeat, "{}")?;
        Ok(client)
    }

    fn context(
        dir: &Path,
        sources: SourcesConfig,
        client: HubClient,
    ) -> Result<AgentRunContext, Box<dyn std::error::Error>> {
        let env = AgentEnv {
            config: LocalConfig::default(),
            config_path: dir.join("missing-config.json"),
            sources,
            db_path: dir.join("db/tokonomi.sqlite"),
            credentials_path: dir.join("credentials.json"),
        };
        Ok(AgentRunContext::new(&env, Some(client), Box::new(|_| {}))?)
    }

    #[test]
    fn reload_config_swaps_sources_and_keeps_last_valid_on_rejection()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::TempDir::new()?;
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        let config_path = dir.path().join("config.json");
        let write = |codex: &Path| {
            std::fs::write(
                &config_path,
                format!(
                    r#"{{"sources":{{"claude_code":{{"enabled":false}},"antigravity":{{"enabled":false}},"codex":{{"sessions_dirs":[{:?}]}}}}}}"#,
                    codex
                ),
            )
        };
        write(&a)?;
        let env = AgentEnv {
            config: LocalConfig::default(),
            config_path: config_path.clone(),
            sources: SourcesConfig::default(),
            db_path: dir.path().join("db/tokonomi.sqlite"),
            credentials_path: dir.path().join("credentials.json"),
        };
        let mut ctx = AgentRunContext::new(&env, None, Box::new(|_| {}))?;
        assert!(ctx.reload_config(&RescanReason::Startup));
        assert_eq!(ctx.sources.codex_sessions_dirs, std::slice::from_ref(&a));
        assert!(!ctx.reload_config(&RescanReason::FsEvents(Vec::new())));

        write(&b)?;
        assert!(ctx.reload_config(&RescanReason::FsEvents(Vec::new())));
        assert_eq!(ctx.sources.codex_sessions_dirs, std::slice::from_ref(&b));

        std::fs::write(&config_path, "{ not json")?;
        assert!(!ctx.reload_config(&RescanReason::FsEvents(Vec::new())));
        assert_eq!(ctx.sources.codex_sessions_dirs, std::slice::from_ref(&b));
        assert!(ctx.reload_config(&RescanReason::Periodic));
        assert_eq!(ctx.sources.codex_sessions_dirs, [b]);
        Ok(())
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
    fn captures_and_uploads_antigravity_chunks_and_skips_summary_dbs()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::TempDir::new()?;
        let ag = dir.path().join("ag");
        std::fs::create_dir_all(&ag)?;
        for name in ["x.db", "conversation_summaries.db"] {
            let conn = rusqlite::Connection::open(ag.join(name))?;
            conn.execute_batch(
                "CREATE TABLE steps (idx INTEGER PRIMARY KEY, data BLOB);
                 INSERT INTO steps VALUES (1, x'0801');",
            )?;
        }
        let sources = SourcesConfig {
            antigravity_dirs: vec![ag.clone()],
            ..SourcesConfig::default()
        };
        let mut ctx = context(dir.path(), sources.clone(), accept_all_client()?)?;
        ctx.capture_traces(&sources);
        ctx.sync_traces(false);
        assert_eq!(ctx.chunks_uploaded, 1);
        let key = |n: &str| ag.join(n).to_string_lossy().into_owned();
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
        let proj = dir.path().join("claude/proj");
        std::fs::create_dir_all(&proj)?;
        std::fs::write(
            proj.join("s1.jsonl"),
            concat!(
                r#"{"type":"assistant","sessionId":"s1","isSidechain":false,"requestId":"r1","timestamp":"2026-12-09T10:00:00Z","message":{"id":"m1","role":"assistant","model":"claude-opus-5-5","usage":{"input_tokens":10,"output_tokens":2}}}"#,
                "\n"
            ),
        )?;
        let sources = SourcesConfig {
            claude_projects_dirs: vec![dir.path().join("claude")],
            ..SourcesConfig::default()
        };
        let mut ctx = context(dir.path(), sources, accept_all_client()?)?;
        assert_eq!(ctx.handle_reason(&RescanReason::FsEvents(Vec::new()))?, 0);
        assert!(ctx.store.list_usage_events(None)?.is_empty());
        assert_eq!(ctx.handle_reason(&RescanReason::Periodic)?, 1);
        assert_eq!(ctx.events_synced, 1);
        let local = ctx.store.local_machine_record()?;
        assert!(local.last_seen_at_us.is_some());
        assert_eq!(local.os.as_deref(), Some(std::env::consts::OS));
        Ok(())
    }

    #[test]
    fn trace_excluded_projects_are_captured_locally_but_never_uploaded()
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

        let sources = SourcesConfig {
            claude_projects_dirs: Vec::new(),
            codex_sessions_dirs: vec![codex_dir],
            antigravity_dirs: vec![ag_dir],
        };
        let mut ctx = context(
            dir.path(),
            sources.clone(),
            policy_client(Box::new(ExcludePolicy))?,
        )?;
        ctx.store.commit_local_scan_batch(
            &tokonomi_store::store::SourceCursor {
                source_path: "/seed".to_owned(),
                ..tokonomi_store::store::SourceCursor::default()
            },
            &[UsageEvent {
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
            }],
        )?;
        ctx.attribution.hydrate(&ctx.store)?;
        ctx.capture_traces(&sources);
        ctx.sync_traces(false);
        assert_eq!(ctx.chunks_uploaded, 0);
        let local = ctx.store.local_machine_id()?;
        let chunks = ctx.store.list_trace_chunks(Some(&local))?;
        assert_eq!(chunks.len(), 2);
        assert!(chunks.iter().all(|c| c.synced_at_us.is_none()));
        let mut projects: Vec<_> = chunks.iter().filter_map(|c| c.project.clone()).collect();
        projects.sort();
        assert_eq!(projects, ["/blocked/ag", "/blocked/codex"]);
        Ok(())
    }
}
