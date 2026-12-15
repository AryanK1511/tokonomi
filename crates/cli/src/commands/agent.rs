use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use tokonomi_agent::auth::{
    AgentAuthError, CurlHubTransport, EnrollOptions, HubClient, HubTransport,
    default_credentials_path, enroll_with_local_machine_id, load_credentials,
};
use tokonomi_agent::lifecycle::collect_agent_status;
use tokonomi_agent::live_config::{ConfigReloadOutcome, LiveConfigLoader};
use tokonomi_agent::service::{ServiceInstaller, ServicePlatform, ServiceSpec};
use tokonomi_agent::syncer::{EventSyncer, SyncOutcome, SystemJitterRng};
use tokonomi_agent::trace_capturer::TraceCapturer;
use tokonomi_agent::trace_source::session_id_for;
use tokonomi_agent::trace_syncer::TraceSyncer;
use tokonomi_agent::watcher::{
    LiveWatcher, NotifyWatchBackend, RescanReason, ShutdownSignal, SystemWatcherClock,
    WatcherRunReport,
};
use tokonomi_core::blob::LocalFsBlobStore;
use tokonomi_core::model::Tool;
use tokonomi_store::{TokonomiStore, peek_local_machine_id};

use crate::cli::{CliError, next_value, system_hostname};
use crate::config::{
    SourcesConfig, WatcherConfig, default_config_path, default_db_path, home_dir, load_config,
};
#[cfg(test)]
use crate::scanner::source_files;
use crate::scanner::{ProjectAttribution, agent_sources, scan_files, scan_into_store};
use tokonomi_agent::watcher::plan_watch_directories;
use tokonomi_integrations::registry::{TraceFormat, trace_format};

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
    config_path: PathBuf,
    sources: SourcesConfig,
    db_path: PathBuf,
    credentials_path: PathBuf,
}

fn load_env(args: &AgentArgs) -> Result<AgentEnv, CliError> {
    let config = load_config(args.config_path.as_deref(), &default_config_path())?;
    Ok(AgentEnv {
        sources: agent_sources(&config),
        db_path: config.db_path.unwrap_or_else(default_db_path),
        credentials_path: args
            .credentials_path
            .clone()
            .unwrap_or_else(default_credentials_path),
        config_path: args.config_path.clone().unwrap_or_else(default_config_path),
    })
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
        Self::open(
            &env.db_path,
            env.config_path.clone(),
            Some(env.sources.clone()),
            client,
            sleep,
        )
    }

    fn open(
        db: &Path,
        config_path: PathBuf,
        sources: Option<SourcesConfig>,
        client: Option<HubClient>,
        sleep: Box<dyn FnMut(Duration)>,
    ) -> Result<Self, CliError> {
        let store = TokonomiStore::open(db)?;
        let config =
            LiveConfigLoader::load(config_path).map_err(crate::config::ConfigError::from)?;
        let mut attribution = ProjectAttribution::new();
        attribution.hydrate(&store)?;
        Ok(Self {
            blobs: LocalFsBlobStore::new(db.parent().unwrap_or(Path::new("."))),
            store,
            sources: sources.unwrap_or_else(|| agent_sources(config.active())),
            config,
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

    fn watcher_config(&self) -> WatcherConfig {
        let mut watcher = self.config.active().watcher;
        if self.client.is_some() {
            watcher.rescan_interval_secs = watcher.rescan_interval_secs.min(300);
        }
        watcher
    }

    fn sync_events(&mut self) {
        let Some(client) = self.client.as_mut().filter(|c| !c.is_stopped()) else {
            return;
        };
        let config = self.config.active();
        self.syncer.set_account_inventory(
            tokonomi_integrations::registry::account_inventory(&self.store, &config.billing)
                .unwrap_or_default(),
        );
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
                if out.chunks_uploaded > 0 {
                    self.syncer.record_contact(Instant::now());
                }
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

    fn capture_traces(&mut self, files: &[(Tool, PathBuf)]) {
        for (tool, path) in files {
            let project = trace_project(&mut self.attribution, *tool, path);
            capture_trace(
                &mut self.capturer,
                &mut self.store,
                &self.blobs,
                &self.config.active().capture,
                project.as_deref(),
                *tool,
                path,
            );
        }
    }

    fn record_local_activity(&mut self) {
        let now = Timestamp::now();
        if let Err(err) = self.store.update_local_machine_seen(
            &self.hostname,
            std::env::consts::OS,
            std::env::consts::ARCH,
            env!("CARGO_PKG_VERSION"),
            now.as_microsecond(),
        ) {
            eprintln!("warning: cannot update local machine activity: {err}");
        }
    }

    fn sweep_retention(&mut self) {
        if let Err(err) = self.capturer.sweep_retention(
            &mut self.store,
            &self.blobs,
            &self.config.active().capture,
            Timestamp::now(),
        ) {
            eprintln!("warning: trace retention sweep failed: {err}");
        }
    }

    fn handle_watch_event(&mut self, reason: RescanReason) -> bool {
        let refreshed = self.reload_config(&reason);
        let pass = if refreshed && matches!(reason, RescanReason::FsEvents(_)) {
            RescanReason::Periodic
        } else {
            reason
        };
        if let Err(err) = self.handle_reason(&pass) {
            eprintln!("warning: scan pass failed: {err}");
        }
        refreshed
    }

    fn handle_reason(&mut self, reason: &RescanReason) -> Result<u64, CliError> {
        let changed = match reason {
            RescanReason::FsEvents(paths) => Some(paths.as_slice()),
            _ => None,
        };
        let policy = &self.config.active().capture;
        let mut unresolved = Vec::new();
        let stats = scan_files(&mut self.store, &self.sources, changed, &mut |file| {
            for event in file.events {
                self.attribution.attribute(event);
            }
            if !policy.traces || trace_format(file.tool).is_none() {
                return;
            }
            // A subagent can sort before its parent. Retry attribution after all sessions
            // have been seen, before applying project exclusions or advancing trace cursors.
            let Some(project) = trace_project(&mut self.attribution, file.tool, file.path) else {
                unresolved.push((file.tool, file.path.to_owned()));
                return;
            };
            capture_trace(
                &mut self.capturer,
                file.store,
                &self.blobs,
                policy,
                Some(&project),
                file.tool,
                file.path,
            );
        })?;
        self.capture_traces(&unresolved);
        self.record_local_activity();
        self.sweep_retention();
        self.sync_events();
        self.sync_traces(matches!(reason, RescanReason::Startup));
        Ok(stats.events_upserted)
    }
}

fn trace_project(attribution: &mut ProjectAttribution, tool: Tool, path: &Path) -> Option<String> {
    if trace_format(tool) == Some(TraceFormat::AntigravityDb) {
        attribution
            .project(tool, &session_id_for(tool, path))
            .map(str::to_owned)
    } else {
        attribution.jsonl_project(tool, path)
    }
}

fn capture_trace(
    capturer: &mut TraceCapturer,
    store: &mut TokonomiStore,
    blobs: &LocalFsBlobStore,
    policy: &tokonomi_core::config::CapturePolicy,
    project: Option<&str>,
    tool: Tool,
    path: &Path,
) {
    if !policy.traces {
        return;
    }
    let Some(format) = trace_format(tool) else {
        return;
    };
    let now = Timestamp::now();
    let result = if format == TraceFormat::AntigravityDb {
        capturer.capture_antigravity_db(store, blobs, policy, path, project, now)
    } else {
        capturer.capture_jsonl_file(store, blobs, policy, tool, path, project, now)
    };
    if let Err(err) = result {
        eprintln!(
            "warning: trace capture failed for {}: {err}",
            path.display()
        );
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

    let shutdown = ShutdownSignal::new();
    shutdown
        .register_os_signals()
        .map_err(|e| CliError::Args(e.to_string()))?;
    let _account_worker = super::account::worker(env.config_path, env.db_path, false);
    let report = watch(ctx, &shutdown)?;
    Ok(format!(
        "Agent stopped after {} startup, {} periodic, {} wake, {} fs scans\n",
        report.startup_scans,
        report.periodic_scans,
        report.wake_jump_scans,
        report.fs_event_batches
    ))
}

#[cfg(feature = "hub")]
pub(super) fn collect_local(
    config: PathBuf,
    db: PathBuf,
    shutdown: ShutdownSignal,
) -> Result<(), CliError> {
    let mut ctx = AgentRunContext::open(
        &db,
        config.clone(),
        None,
        None,
        Box::new(std::thread::sleep),
    )?;
    ctx.record_local_activity();
    let _account_worker = super::account::worker(config, db, true);
    watch(ctx, &shutdown)?;
    Ok(())
}

fn watch(
    mut ctx: AgentRunContext,
    shutdown: &ShutdownSignal,
) -> Result<WatcherRunReport, CliError> {
    let backend = NotifyWatchBackend::new().map_err(|e| CliError::Args(e.to_string()))?;
    let mut watcher = LiveWatcher::new(
        backend,
        SystemWatcherClock,
        ctx.sources.clone(),
        ctx.watcher_config(),
        Duration::from_millis(50),
    );
    watcher
        .run_with_reload(shutdown, |reason| {
            let refreshed = ctx.handle_watch_event(reason);
            refreshed.then(|| (ctx.sources.clone(), ctx.watcher_config()))
        })
        .map_err(|e| CliError::Args(e.to_string()))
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

fn run_agent_enroll(
    args: &[String],
    transport: &dyn HubTransport,
    credentials_path: &Path,
    local_machine_id: Option<&str>,
) -> Result<String, CliError> {
    let mut positional = Vec::new();
    let mut allow_insecure_http = false;
    let mut force = false;
    let mut hostname = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--allow-insecure-http" => allow_insecure_http = true,
            "--force" => force = true,
            "--hostname" => hostname = Some(next_value(&mut it, "--hostname")?),
            other if other.starts_with("--") => {
                return Err(CliError::Args(format!(
                    "unknown argument for `tokonomi agent enroll`: {other}"
                )));
            }
            other => positional.push(other.to_owned()),
        }
    }
    let [hub_url, join_token] = positional.as_slice() else {
        return Err(CliError::Args(
            "usage: tokonomi agent enroll <hub_url> <join_token> [--allow-insecure-http] [--force] [--hostname <name>]"
                .to_owned(),
        ));
    };
    let hostname = hostname.unwrap_or_else(system_hostname);
    let credentials = enroll_with_local_machine_id(
        transport,
        &EnrollOptions {
            hub_url,
            join_token,
            hostname: &hostname,
            credentials_path,
            allow_insecure_http,
            force,
        },
        local_machine_id,
    )?;
    Ok(format!(
        "Enrolled as machine {}; credentials saved to {}\n",
        credentials.machine_id,
        credentials_path.display()
    ))
}

pub(crate) fn run_agent(args: &[String]) -> Result<String, CliError> {
    let home = crate::config::home_dir().unwrap_or_else(|| PathBuf::from("."));
    run_agent_with(
        args,
        &|| Box::new(CurlHubTransport),
        &tokonomi_agent::service::OsServiceInstaller::new(home),
    )
}

pub fn run_agent_with(
    args: &[String],
    transport: TransportFactory<'_>,
    installer: &dyn tokonomi_agent::service::ServiceInstaller,
) -> Result<String, CliError> {
    if let Some((first, rest)) = args.split_first() {
        if first == "enroll" {
            let local_machine_id = peek_local_machine_id(&default_db_path()).ok().flatten();
            return run_agent_enroll(
                rest,
                transport().as_ref(),
                &default_credentials_path(),
                local_machine_id.as_deref(),
            );
        }
        if let Some(result) = run_agent_subcommand(first, rest, transport, installer) {
            return result;
        }
    }
    let mut config_path: Option<PathBuf> = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--config" => config_path = Some(PathBuf::from(next_value(&mut it, "--config")?)),
            "--once" => {}
            other => {
                return Err(CliError::Args(format!(
                    "unknown argument for `tokonomi agent`: {other}"
                )));
            }
        }
    }

    let default_cfg = default_config_path();
    let config = load_config(config_path.as_deref(), &default_cfg)?;
    let db_path = config.db_path.clone().unwrap_or_else(default_db_path);
    let mut store = TokonomiStore::open(&db_path)?;
    let sources = agent_sources(&config);
    let plan = plan_watch_directories(&sources);
    let stats = scan_into_store(&mut store, &sources)?;
    Ok(format!(
        "Scanned {} files ({} events); watching {} directories ({} missing)\n",
        stats.files_scanned,
        stats.events_upserted,
        plan.watched.len(),
        plan.missing.len()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokonomi_agent::auth::{AgentEndpoint, Credentials, HubResponse};
    use tokonomi_core::model::UsageEvent;

    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct AcceptAll {
        heartbeats: Arc<AtomicUsize>,
    }

    impl HubTransport for AcceptAll {
        fn post(&self, url: &str, _b: Option<&str>, _j: &str) -> Result<HubResponse, String> {
            if url.ends_with("/heartbeat") {
                self.heartbeats.fetch_add(1, Ordering::Relaxed);
            }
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
        policy_client(Box::new(AcceptAll::default()))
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
                    r#"{{"watcher":{{"rescan_interval_secs":900}},"sources":{{"claude_code":{{"enabled":false}},"antigravity":{{"enabled":false}},"codex":{{"sessions_dirs":[{:?}]}}}}}}"#,
                    codex
                ),
            )
        };
        write(&a)?;
        let env = AgentEnv {
            config_path: config_path.clone(),
            sources: SourcesConfig::default(),
            db_path: dir.path().join("db/tokonomi.sqlite"),
            credentials_path: dir.path().join("credentials.json"),
        };
        let mut ctx = AgentRunContext::new(&env, None, Box::new(|_| {}))?;
        assert!(ctx.reload_config(&RescanReason::Startup));
        assert_eq!(ctx.sources.dirs(Tool::Codex), std::slice::from_ref(&a));
        assert!(!ctx.reload_config(&RescanReason::FsEvents(Vec::new())));

        std::fs::create_dir(&b)?;
        let log = b.join("session.jsonl");
        std::fs::write(&log, "{}\n")?;
        std::fs::File::open(&log)?.set_modified(std::time::UNIX_EPOCH)?;
        write(&b)?;
        assert!(ctx.handle_watch_event(RescanReason::FsEvents(vec![config_path.clone()])));
        assert!(
            ctx.store
                .get_trace_cursor(&log.to_string_lossy())?
                .is_some_and(|cursor| cursor.next_seq == 1)
        );
        assert_eq!(ctx.sources.dirs(Tool::Codex), std::slice::from_ref(&b));

        std::fs::write(&config_path, "{ not json")?;
        assert!(!ctx.reload_config(&RescanReason::FsEvents(Vec::new())));
        assert_eq!(ctx.sources.dirs(Tool::Codex), std::slice::from_ref(&b));
        assert!(ctx.reload_config(&RescanReason::Periodic));
        assert_eq!(ctx.sources.dirs(Tool::Codex), [b]);
        ctx.handle_reason(&RescanReason::Periodic)?;
        assert!(ctx.client.is_none());
        assert_eq!(ctx.watcher_config().rescan_interval_secs, 900);
        ctx.client = Some(accept_all_client()?);
        assert_eq!(ctx.watcher_config().rescan_interval_secs, 300);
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
        let sources =
            SourcesConfig::from([(tokonomi_core::model::Tool::Antigravity, vec![ag.clone()])]);
        let mut ctx = context(dir.path(), sources.clone(), accept_all_client()?)?;
        ctx.handle_reason(&RescanReason::FsEvents(vec![ag.clone()]))?;
        assert_eq!(ctx.chunks_uploaded, 1);
        let key = |n: &str| ag.join(n).to_string_lossy().into_owned();
        assert!(ctx.store.get_trace_cursor(&key("x.db"))?.is_some());
        assert!(
            ctx.store
                .get_trace_cursor(&key("conversation_summaries.db"))?
                .is_none()
        );

        let transport = AcceptAll::default();
        let heartbeats = Arc::clone(&transport.heartbeats);
        let client = policy_client(Box::new(transport))?;
        let mut ctx = context(&dir.path().join("idle"), sources.clone(), client)?;
        ctx.capture_traces(&source_files(&sources, None));

        // Only the first pass has a pending chunk to refresh the idle timer.
        for expected_heartbeats in [1, 2] {
            ctx.syncer
                .record_contact(Instant::now() - Duration::from_secs(300));
            ctx.sync_traces(false);
            assert_eq!(ctx.chunks_uploaded, 1);
            ctx.sync_events();
            assert_eq!(heartbeats.load(Ordering::Relaxed), expected_heartbeats);
        }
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
        let sources = SourcesConfig::from([(
            tokonomi_core::model::Tool::ClaudeCode,
            vec![dir.path().join("claude")],
        )]);
        let mut ctx = context(dir.path(), sources, accept_all_client()?)?;
        let old = proj.join("s1.jsonl");
        let changed = proj.join("changed.jsonl");
        std::fs::write(&changed, "{}\n")?;
        for path in [&old, &changed] {
            std::fs::File::open(path)?.set_modified(std::time::UNIX_EPOCH)?;
        }
        assert_eq!(ctx.handle_reason(&RescanReason::FsEvents(Vec::new()))?, 0);
        assert!(!ctx.handle_watch_event(RescanReason::FsEvents(vec![
            changed.clone(),
            changed.clone()
        ])));
        assert!(
            ctx.store
                .get_trace_cursor(&changed.to_string_lossy())?
                .is_some_and(|cursor| cursor.next_seq == 1)
        );
        assert!(
            ctx.store
                .get_trace_cursor(&old.to_string_lossy())?
                .is_none()
        );
        assert!(ctx.store.list_usage_events(None)?.is_empty());
        assert_eq!(ctx.handle_reason(&RescanReason::Periodic)?, 1);
        assert!(
            ctx.store
                .get_trace_cursor(&old.to_string_lossy())?
                .is_some_and(|cursor| cursor.next_seq == 1)
        );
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

        let sources = SourcesConfig::from([
            (tokonomi_core::model::Tool::ClaudeCode, Vec::new()),
            (tokonomi_core::model::Tool::Codex, vec![codex_dir]),
            (tokonomi_core::model::Tool::Antigravity, vec![ag_dir]),
        ]);
        let mut ctx = context(
            dir.path(),
            sources.clone(),
            policy_client(Box::new(ExcludePolicy))?,
        )?;
        ctx.store.commit_local_scan_batch(
            &tokonomi_store::SourceCursor {
                source_path: "/seed".to_owned(),
                ..tokonomi_store::SourceCursor::default()
            },
            &[UsageEvent {
                provider: None,
                billing_method: None,
                plan: None,
                actual_spend_nanodollars: None,
                response_hash: None,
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
        ctx.capture_traces(&source_files(&sources, None));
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

#[cfg(test)]
mod enroll_tests {
    use super::*;
    use std::sync::Mutex;

    use tokonomi_agent::auth::HubResponse;

    #[derive(Default)]
    struct RecordingTransport(Mutex<Vec<String>>);

    impl HubTransport for RecordingTransport {
        fn post(
            &self,
            _url: &str,
            _bearer: Option<&str>,
            body: &str,
        ) -> Result<HubResponse, String> {
            self.0.lock().unwrap().push(body.to_owned());
            Ok(HubResponse {
                status: 201,
                body: r#"{"machine_id":"m_test","machine_secret":"tks_abc"}"#.to_owned(),
            })
        }
    }

    fn run_agent_enroll(
        args: &[String],
        transport: &dyn HubTransport,
        credentials_path: &Path,
    ) -> Result<String, CliError> {
        super::run_agent_enroll(args, transport, credentials_path, None)
    }

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| (*w).to_owned()).collect()
    }

    fn sent_hostname(transport: &RecordingTransport) -> String {
        let bodies = transport.0.lock().unwrap();
        let body: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
        body["hostname"].as_str().unwrap().to_owned()
    }

    #[test]
    fn agent_enroll_parses_flags_and_writes_credentials() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("credentials.json");
        let transport = RecordingTransport::default();
        let out = run_agent_enroll(
            &args(&[
                "http://hub.example.com",
                "tkj_x",
                "--hostname",
                "box",
                "--allow-insecure-http",
            ]),
            &transport,
            &path,
        )
        .unwrap();
        assert!(
            out.contains("m_test") && out.contains(&path.display().to_string()),
            "{out}"
        );
        assert_eq!(sent_hostname(&transport), "box");
        assert!(path.exists());

        let again = run_agent_enroll(
            &args(&["https://hub.example.com", "tkj_x"]),
            &transport,
            &path,
        );
        assert!(again.is_err());
        let forced = run_agent_enroll(
            &args(&["https://hub.example.com", "tkj_x", "--force"]),
            &transport,
            &path,
        );
        assert!(forced.is_ok());
    }

    #[test]
    fn agent_enroll_defaults_hostname_to_system_hostname() {
        let dir = tempfile::TempDir::new().unwrap();
        let transport = RecordingTransport::default();
        run_agent_enroll(
            &args(&["https://hub.example.com", "tkj_x"]),
            &transport,
            &dir.path().join("credentials.json"),
        )
        .unwrap();
        let expected = std::process::Command::new("hostname")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "unknown".to_owned());
        assert_eq!(sent_hostname(&transport), expected);
        assert_ne!(expected, "");
    }

    #[test]
    fn agent_enroll_rejects_unknown_flags_and_wrong_arity() {
        let transport = RecordingTransport::default();
        let path = Path::new("/nonexistent/credentials.json");
        let err = run_agent_enroll(&args(&["https://h", "tkj_x", "--bogus"]), &transport, path)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("unknown argument") && err.contains("--bogus"),
            "{err}"
        );
        let err = run_agent_enroll(&args(&["https://h"]), &transport, path)
            .unwrap_err()
            .to_string();
        assert!(err.starts_with("usage"), "{err}");
        assert!(
            run_agent_enroll(
                &args(&["https://h", "tkj_x", "--hostname"]),
                &transport,
                path
            )
            .is_err()
        );
        assert!(transport.0.lock().unwrap().is_empty());
    }

    #[test]
    fn agent_scans_configured_sources_and_rejects_unknown_flags() {
        let dir = tempfile::TempDir::new().unwrap();
        let cfg = dir.path().join("config.json");
        std::fs::write(
            &cfg,
            serde_json::json!({
                "db_path": dir.path().join("t.sqlite"),
                "sources": { "claude_code": { "projects_dirs": [dir.path().join("missing")] },
                    "codex": { "sessions_dirs": [dir.path().join("missing")] }, "antigravity": { "conversations_dirs": [] } }
            })
            .to_string(),
        )
        .unwrap();
        let out = run_agent(&args(&["--config", &cfg.display().to_string(), "--once"])).unwrap();
        assert!(out.starts_with("Scanned 0 files"), "{out}");
        let err = run_agent(&args(&["--bogus"])).unwrap_err().to_string();
        assert!(
            err.contains("unknown argument for `tokonomi agent`"),
            "{err}"
        );
    }
}
