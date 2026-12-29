use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

mod collection;
mod workers;
use collection::{Capture, Collection, Settings};
use workers::watch;

use jiff::Timestamp;
use tokonomi_agent::auth::{
    AgentAuthError, CurlHubTransport, EnrollOptions, HubClient, HubTransport,
    default_credentials_path, enroll_with_local_machine_id, load_credentials,
};
use tokonomi_agent::lifecycle::collect_agent_status;
use tokonomi_agent::live_config::{ConfigReloadOutcome, LiveConfigLoader};
use tokonomi_agent::scanner::ScanPlan;
use tokonomi_agent::service::{ServiceInstaller, ServicePlatform, ServiceSpec};
use tokonomi_agent::syncer::{EventSyncer, SyncOutcome, SystemJitterRng};
use tokonomi_agent::trace_syncer::TraceSyncer;
use tokonomi_agent::watcher::{RescanReason, ShutdownSignal};
use tokonomi_core::blob::ChunkBlobStore;
use tokonomi_core::blob::LocalFsBlobStore;
use tokonomi_core::progress::StageStatus;
use tokonomi_store::{TokonomiStore, peek_local_machine_id};

use crate::cli::{CliError, next_value, system_hostname};
use crate::config::{
    SourcesConfig, WatcherConfig, default_config_path, default_db_path, home_dir, load_config,
};
use crate::scanner::{Collector, ScanStats, agent_sources};
use tokonomi_agent::watcher::plan_watch_directories;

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
    blobs: Arc<dyn ChunkBlobStore>,
    config: LiveConfigLoader,
    sources: SourcesConfig,
    client: Option<HubClient>,
    syncer: EventSyncer,
    upload: Option<HubClient>,
    collection: Collection,
    collector: Collector,
    hostname: String,
    sleep: Box<dyn FnMut(Duration) + Send>,
    events_synced: u64,
    chunks_uploaded: u64,
}

impl AgentRunContext {
    fn new(
        env: &AgentEnv,
        client: Option<HubClient>,
        sleep: Box<dyn FnMut(Duration) + Send>,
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
        sleep: Box<dyn FnMut(Duration) + Send>,
    ) -> Result<Self, CliError> {
        let store = TokonomiStore::open(db)?;
        let config = LiveConfigLoader::load_for_db(config_path, Some(db.to_owned()))
            .map_err(crate::config::ConfigError::from)?;
        let collector = Collector::new(&store)?;
        let sources = sources.unwrap_or_else(|| agent_sources(config.active()));
        Ok(Self {
            blobs: Arc::new(LocalFsBlobStore::new(db.parent().unwrap_or(Path::new(".")))),
            store,
            collection: Collection::new(Settings {
                sources: sources.clone(),
                capture: config.active().capture.clone(),
                sync: config.active().sync,
            }),
            sources,
            config,
            client,
            syncer: EventSyncer::new(),
            upload: None,
            collector,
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
        if let Ok(mut settings) = self.collection.active.write() {
            *settings = Settings {
                sources: self.sources.clone(),
                capture: self.config.active().capture.clone(),
                sync: self.config.active().sync,
            };
        }
        true
    }

    fn watcher_config(&self) -> WatcherConfig {
        let mut watcher = self.config.active().watcher;
        if self.client.is_some() {
            watcher.rescan_interval_secs = watcher.rescan_interval_secs.min(300);
        }
        watcher
    }

    fn sync_events(&mut self) -> Result<bool, AgentAuthError> {
        self.contact(false)
    }

    fn contact(&mut self, progress_only: bool) -> Result<bool, AgentAuthError> {
        let Some(client) = self.client.as_mut() else {
            return Ok(false);
        };
        let config = self.collection.settings();
        self.syncer
            .track_progress(self.collection.report.clone(), progress_only);
        let outcome = self.syncer.drain_once(
            &mut self.store,
            client,
            &config.capture,
            &config.sync,
            Instant::now(),
            Timestamp::now(),
            &mut SystemJitterRng,
        );
        let success = matches!(outcome, Ok(SyncOutcome::Synced { .. } | SyncOutcome::Idle));
        if !progress_only {
            self.collection.finish_usage_sync(if success {
                StageStatus::Idle
            } else {
                StageStatus::Error
            });
        }
        match outcome {
            Ok(SyncOutcome::Synced { events_synced, .. }) => {
                self.events_synced += events_synced;
                Ok(true)
            }
            Ok(SyncOutcome::Idle) => Ok(true),
            Ok(SyncOutcome::RetryScheduled { delay, reason }) => {
                eprintln!("warning: event sync failed ({reason}), retry after {delay:?}");
                Ok(false)
            }
            Ok(SyncOutcome::Revoked) => Err(AgentAuthError::ReEnrollRequired),
            Ok(SyncOutcome::BackedOff { .. }) => Ok(false),
            Err(err) => {
                eprintln!("warning: event sync failed: {err}");
                Ok(false)
            }
        }
    }

    fn wait_with_progress<T>(&mut self, rx: mpsc::Receiver<T>) -> Result<T, AgentAuthError> {
        loop {
            match rx.recv_timeout(workers::PROGRESS_TICK) {
                Ok(result) => return Ok(result),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    self.contact(true)?;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => unreachable!("scoped worker panicked"),
            }
        }
    }

    fn sync_traces(&mut self, backfill: bool) -> Result<(), AgentAuthError> {
        let separate = self.upload.is_some();
        let Some(mut client) = self.upload.take().or_else(|| self.client.take()) else {
            return Ok(());
        };
        let config = self.collection.settings();
        let mut syncer = TraceSyncer::new(Instant::now());
        syncer.track_progress(self.collection.report.clone());
        let mut store = self.store.clone();
        let blobs = self.blobs.clone();
        let mut sleep = std::mem::replace(&mut self.sleep, Box::new(std::thread::sleep));
        let (client, sleep, result) = std::thread::scope(|scope| {
            let (tx, rx) = mpsc::channel();
            scope.spawn(move || {
                let result = syncer.drain_once(
                    &mut store,
                    blobs.as_ref(),
                    &mut client,
                    &config.capture,
                    &config.sync,
                    backfill,
                    Timestamp::now(),
                    &mut sleep,
                );
                let _ = tx.send((client, sleep, result));
            });
            self.wait_with_progress(rx)
        })?;
        self.sleep = sleep;
        if separate {
            self.upload = Some(client);
        } else {
            self.client = Some(client);
        }
        match result {
            Ok(out) => {
                if out.chunks_uploaded > 0 {
                    self.syncer.record_contact(Instant::now());
                }
                self.chunks_uploaded += out.chunks_uploaded;
                for warning in out.warnings {
                    eprintln!("warning: {warning}");
                }
                if out.stopped {
                    return Err(AgentAuthError::ReEnrollRequired);
                }
            }
            Err(err) => {
                eprintln!("warning: trace sync failed: {err}");
            }
        }
        Ok(())
    }

    #[cfg(test)]
    fn collect(&mut self, changed: Option<&[PathBuf]>) -> Result<ScanStats, CliError> {
        Ok(self.collector.scan_and_capture(
            &mut self.store,
            &self.sources,
            changed,
            self.blobs.as_ref(),
            &self.config.active().capture,
        )?)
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

    fn plan(&self, reason: &RescanReason) -> Result<ScanPlan, CliError> {
        let changed = match reason {
            RescanReason::FsEvents(paths) => Some(paths.as_slice()),
            _ => None,
        };
        let plan = ScanPlan::collect(&self.sources, changed);
        plan.report_missing(&self.store, &self.sources, &self.config.active().capture)?;
        Ok(plan)
    }

    fn ingest(&mut self, plan: ScanPlan) -> Result<ScanStats, CliError> {
        let active = &self.collection;
        let stats = plan.ingest(
            &mut self.collector,
            &mut self.store,
            &active.settings().sources,
            &|tool, path| active.active.read().is_ok_and(|s| s.includes(tool, path)),
            &mut |tool| active.finished(tool, false),
        )?;
        self.record_local_activity();
        Ok(stats)
    }

    #[cfg(test)]
    fn handle_watch_event(&mut self, reason: RescanReason) -> bool {
        let refreshed = self.reload_config(&reason);
        let pass = if refreshed && matches!(reason, RescanReason::FsEvents(_)) {
            RescanReason::Periodic
        } else {
            reason
        };
        if let Err(err) = self.handle_reason(&pass) {
            eprintln!("warning: {err}");
        }
        refreshed
    }

    fn handle_reason(&mut self, reason: &RescanReason) -> Result<u64, CliError> {
        let plan = self.plan(reason)?;
        self.collection.begin(&plan, true);
        self.collection.begin(&plan, false);
        let mut capture = Capture::new(self);
        let traces = plan.clone();
        let (stats, ready) = std::thread::scope(|scope| -> Result<_, CliError> {
            let (tx, rx) = mpsc::channel();
            scope.spawn(move || {
                capture.run(traces);
                let _ = tx.send(());
            });
            let stats = self.ingest(plan)?;
            let ready = self.sync_events()?;
            self.wait_with_progress(rx)?;
            Ok((stats, ready))
        })?;
        if ready {
            self.sync_traces(matches!(reason, RescanReason::Startup))?;
        }
        Ok(stats.events_upserted)
    }

    fn run_once(&mut self) -> Result<u64, CliError> {
        self.reload_config(&RescanReason::Startup);
        let scanned = self.handle_reason(&RescanReason::Startup)?;
        // After a failed ingest the final error report must also observe backoff.
        if let Some(at) = self.syncer.retry_at()
            && self
                .client
                .as_ref()
                .is_some_and(|client| client.policy().is_some())
        {
            std::thread::sleep(at.saturating_duration_since(Instant::now()));
        }
        self.contact(true)?;
        Ok(scanned)
    }
}

fn run_agent_run(args: &[String], transport: TransportFactory<'_>) -> Result<String, CliError> {
    run_collector(args, transport, None, None)
}

pub fn run_agent_with_archive(
    args: &[String],
    transport: TransportFactory<'_>,
    shutdown: ShutdownSignal,
    archive: Arc<dyn ChunkBlobStore>,
) -> Result<String, CliError> {
    let Some((command, rest)) = args.split_first() else {
        return Err(CliError::Args("expected agent run".into()));
    };
    if command != "run" {
        return Err(CliError::Args("expected agent run".into()));
    }
    run_collector(rest, transport, Some(shutdown), Some(archive))
}

fn run_collector(
    args: &[String],
    transport: TransportFactory<'_>,
    shutdown: Option<ShutdownSignal>,
    archive: Option<Arc<dyn ChunkBlobStore>>,
) -> Result<String, CliError> {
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
    // The database can become visible to a supervisor before the startup scan finishes.
    let shutdown = match (shutdown, a.once) {
        (Some(stop), _) => stop,
        (None, true) => ShutdownSignal::new(),
        (None, false) => {
            let stop = ShutdownSignal::new();
            stop.register_os_signals()
                .map_err(|e| CliError::Args(e.to_string()))?;
            stop
        }
    };
    let plan = plan_watch_directories(&env.sources);
    let mut ctx = AgentRunContext::new(&env, client, Box::new(std::thread::sleep))?;

    if let Some(blobs) = archive {
        ctx.blobs = blobs;
    }
    if a.once {
        ctx.upload = ctx.client.as_ref().map(|client| client.fork(transport()));
        let scanned = ctx.run_once()?;
        return Ok(format!(
            "Scanned {scanned} events; synced {} events; uploaded {} trace chunks; watching {} directories ({} missing)\n",
            ctx.events_synced,
            ctx.chunks_uploaded,
            plan.watched.len(),
            plan.missing.len()
        ));
    }

    if let Some(client) = &mut ctx.client {
        let active = ctx.collection.active.clone();
        client.follow_settings(move |remote| {
            let current = active.read().unwrap_or_else(|e| e.into_inner());
            tokonomi_core::config::resolve_effective_sync_filter(
                &current.capture,
                &current.sync,
                remote,
            )
        });
    }
    let upload = ctx.client.as_ref().map(|client| client.fork(transport()));
    let report = watch(ctx, &shutdown, upload)?;
    Ok(format!(
        "Agent stopped after {} startup, {} periodic, {} wake, {} fs scans\n",
        report.startup_scans,
        report.periodic_scans,
        report.wake_jump_scans,
        report.fs_event_batches
    ))
}

#[cfg(feature = "hub")]
pub fn collect_local_with_archive(
    config: PathBuf,
    db: PathBuf,
    shutdown: ShutdownSignal,
    archive: Arc<dyn ChunkBlobStore>,
    hub: tokonomi_hub::HubState,
) -> Result<(), CliError> {
    let mut ctx = AgentRunContext::open(&db, config, None, None, Box::new(std::thread::sleep))?;
    ctx.blobs = archive;
    ctx.collection.hub = Some(hub);
    ctx.record_local_activity();
    watch(ctx, &shutdown, None)?;
    Ok(())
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
    Ok(crate::cli::installed_service(
        "agent", &path, platform, installer,
    ))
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
            let config = load_config(None, &default_config_path())?;
            let db = config.db_path.unwrap_or_else(default_db_path);
            let local_machine_id = peek_local_machine_id(&db)?;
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
        return Err(CliError::Args(format!(
            "unknown `tokonomi agent` subcommand: {first} (expected enroll, run, status, resync, or install-service)"
        )));
    }
    Err(CliError::Args(
        "missing `tokonomi agent` subcommand (expected enroll, run, status, resync, or install-service)".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokonomi_agent::auth::{AgentEndpoint, Credentials, HubResponse};
    use tokonomi_core::model::{Tool, UsageEvent};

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
                body: r#"{"collection_policy":{"traces":true,"tools":["claude_code","codex","antigravity"],"exclude_projects":[],"exclude_trace_projects":[]}}"#.to_owned(),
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

    fn new_client(
        transport: Box<dyn HubTransport>,
    ) -> Result<HubClient, Box<dyn std::error::Error>> {
        let creds = Credentials {
            hub_url: "https://hub.example.com".to_owned(),
            machine_id: "m".to_owned(),
            machine_secret: "tks_1".to_owned(),
        };
        Ok(HubClient::new(creds, transport, false)?)
    }

    fn policy_client(
        transport: Box<dyn HubTransport>,
    ) -> Result<HubClient, Box<dyn std::error::Error>> {
        let mut client = new_client(transport)?;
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
        let client = new_client(Box::new(transport))?;
        let mut ctx = context(&dir.path().join("idle"), sources, client)?;
        ctx.collect(None)?;
        ctx.sync_events()?;

        // Only the first pass has a pending chunk to refresh the idle timer.
        for expected_heartbeats in [1, 2] {
            ctx.syncer
                .record_contact(Instant::now() - Duration::from_secs(300));
            ctx.sync_traces(false)?;
            assert_eq!(ctx.chunks_uploaded, 1);
            ctx.sync_events()?;
            assert_eq!(heartbeats.load(Ordering::Relaxed), expected_heartbeats);
        }
        Ok(())
    }

    // Covers: R-LFT-9 R-LFT-16 R-AGNT-16
    #[test]
    fn trace_only_pass_refreshes_policy_and_respects_heartbeat_backoff()
    -> Result<(), Box<dyn std::error::Error>> {
        struct ChangedPolicy {
            status: u16,
            heartbeats: Arc<AtomicUsize>,
        }
        impl HubTransport for ChangedPolicy {
            fn post(
                &self,
                url: &str,
                bearer: Option<&str>,
                body: &str,
            ) -> Result<HubResponse, String> {
                assert!(url.ends_with("/heartbeat"));
                let mut reply = AcceptAll::default().post(url, bearer, body)?;
                if self.heartbeats.fetch_add(1, Ordering::Relaxed) == 1 {
                    reply.status = self.status;
                    if self.status == 200 {
                        reply.body = reply.body.replace(
                            r#""exclude_trace_projects":[]"#,
                            r#""exclude_trace_projects":["/private/repo"]"#,
                        );
                    }
                }
                Ok(reply)
            }

            fn post_bytes(
                &self,
                url: &str,
                bearer: Option<&str>,
                _: &[(&str, String)],
                _: &[u8],
            ) -> Result<HubResponse, String> {
                AcceptAll::default().post(url, bearer, "")
            }
        }

        for status in [200, 503] {
            let dir = tempfile::TempDir::new()?;
            let root = dir.path().join("sessions");
            std::fs::create_dir_all(&root)?;
            let add_session = |id: &str| -> std::io::Result<()> {
                let file = root.join(format!("{id}.jsonl"));
                let line = serde_json::json!({"type":"user", "sessionId":id, "cwd":"/private/repo", "message":{"content":"private prompt"}});
                std::fs::write(&file, format!("{line}\n"))?;
                std::fs::File::open(&file)?.set_modified(std::time::UNIX_EPOCH)
            };
            let heartbeats = Arc::new(AtomicUsize::new(0));
            let client = new_client(Box::new(ChangedPolicy {
                status,
                heartbeats: Arc::clone(&heartbeats),
            }))?;
            let sources = SourcesConfig::from([(Tool::ClaudeCode, vec![root.clone()])]);
            let mut ctx = context(dir.path(), sources, client)?;
            add_session("first")?;
            ctx.handle_reason(&RescanReason::Startup)?;
            assert_eq!(ctx.chunks_uploaded, 1);
            assert_eq!(heartbeats.load(Ordering::Relaxed), 1);
            add_session("second")?;
            ctx.handle_reason(&RescanReason::Periodic)?;
            assert_eq!(
                ctx.chunks_uploaded, 1,
                "sent with stale policy after HTTP {status}"
            );
            assert_eq!(ctx.store.list_local_unsynced_chunks(1)?.len(), 1);
            assert_eq!(heartbeats.load(Ordering::Relaxed), 2);
            ctx.handle_reason(&RescanReason::Periodic)?;
            let expected = if status == 503 { 1 } else { 2 };
            assert_eq!(ctx.chunks_uploaded, expected);
            assert_eq!(
                heartbeats.load(Ordering::Relaxed),
                usize::try_from(expected)? + 1
            );
        }
        Ok(())
    }

    #[derive(Clone, Default)]
    struct UploadHub {
        attempts: Arc<std::sync::Mutex<Vec<(String, Instant)>>>,
        reports: Arc<std::sync::Mutex<Vec<(String, String)>>>,
        fail_first: bool,
    }

    impl HubTransport for UploadHub {
        fn post(&self, url: &str, bearer: Option<&str>, body: &str) -> Result<HubResponse, String> {
            if url.ends_with("/heartbeat") {
                let payload: serde_json::Value =
                    serde_json::from_str(body).map_err(|e| e.to_string())?;
                let stage = &payload["progress"]["tools"]["claude_code"];
                self.reports.lock().unwrap().push((
                    stage["usage_sync"].as_str().unwrap_or_default().to_owned(),
                    stage["trace_sync"].as_str().unwrap_or_default().to_owned(),
                ));
            } else {
                let mut uploads = self.attempts.lock().unwrap();
                let first = !uploads.iter().any(|(path, _)| path == url);
                uploads.push((url.to_owned(), Instant::now()));
                if self.fail_first && first {
                    return Err("offline".into());
                }
            }
            AcceptAll::default().post(url, bearer, body)
        }

        fn post_bytes(
            &self,
            url: &str,
            bearer: Option<&str>,
            _: &[(&str, String)],
            _: &[u8],
        ) -> Result<HubResponse, String> {
            if !self.fail_first {
                // Hold the request open until its heartbeat reaches the Hub.
                let start = Instant::now();
                while !self
                    .reports
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|(_, trace)| trace == "running")
                {
                    if start.elapsed() > Duration::from_secs(4) {
                        return Err("no progress".into());
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            self.post(url, bearer, "")
        }
    }

    fn upload_context(
        dir: &Path,
        hub: &UploadHub,
    ) -> Result<AgentRunContext, Box<dyn std::error::Error>> {
        let projects = dir.join("projects");
        std::fs::create_dir_all(projects.join("work"))?;
        let log = projects.join("work/s.jsonl");
        std::fs::write(
            &log,
            concat!(
                r#"{"type":"assistant","sessionId":"s","timestamp":"2026-12-09T10:00:00Z","message":{"id":"m","model":"claude-opus-4","usage":{"input_tokens":7}}}"#,
                "\n"
            ),
        )?;
        std::fs::File::open(&log)?.set_modified(std::time::UNIX_EPOCH)?;
        let sources = SourcesConfig::from([(Tool::ClaudeCode, vec![projects])]);
        let client = new_client(Box::new(hub.clone()))?;
        let upload = client.fork(Box::new(hub.clone()));
        let mut ctx = context(dir, sources, client)?;
        ctx.upload = Some(upload);
        Ok(ctx)
    }

    // Covers: R-PROG-1, R-PROG-4, R-AGNT-24
    #[test]
    fn once_reports_usage_then_live_trace_then_idle() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let hub = UploadHub::default();
        let mut ctx = upload_context(dir.path(), &hub)?;
        ctx.run_once()?;
        assert_eq!((ctx.events_synced, ctx.chunks_uploaded), (1, 1));
        let reports = hub.reports.lock().unwrap();
        let stages = reports
            .iter()
            .map(|(u, t)| (u.as_str(), t.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(
            stages,
            [("running", "idle"), ("idle", "running"), ("idle", "idle")]
        );
        Ok(())
    }

    // Covers: R-AGNT-16, R-AGNT-24, R-PROG-4
    #[test]
    fn once_reports_ingest_error_without_retrying_the_batch()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let hub = UploadHub {
            fail_first: true,
            ..Default::default()
        };
        let mut ctx = upload_context(dir.path(), &hub)?;
        ctx.run_once()?;
        let uploads = hub.attempts.lock().unwrap();
        assert_eq!(uploads.len(), 1);
        assert!(uploads[0].1.elapsed() >= Duration::from_secs(1));
        assert_eq!(hub.reports.lock().unwrap().last().unwrap().0, "error");
        assert_eq!(ctx.store.list_local_unsynced_events(1)?.len(), 1);
        Ok(())
    }

    // Covers: R-AGNT-16, R-SYNC-1, R-PROG-1, R-PROG-4
    #[test]
    fn service_retries_both_uploads_without_another_scan() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = tempfile::tempdir()?;
        let hub = UploadHub {
            fail_first: true,
            ..Default::default()
        };
        let mut ctx = upload_context(dir.path(), &hub)?;
        let upload = ctx.upload.take();
        let shutdown = ShutdownSignal::new();
        let stop = shutdown.clone();
        let worker =
            std::thread::spawn(move || watch(ctx, &stop, upload).map_err(|e| e.to_string()));
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            if hub.attempts.lock().unwrap().len() >= 4
                && hub
                    .reports
                    .lock()
                    .unwrap()
                    .last()
                    .is_some_and(|(u, t)| u == "idle" && t == "idle")
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        shutdown.trigger();
        let run = worker.join().map_err(|_| "worker panicked")??;
        assert_eq!((run.periodic_scans, run.fs_event_batches), (0, 0));
        let uploads = hub.attempts.lock().unwrap();
        assert_eq!(uploads.len(), 4);
        for pair in uploads.as_chunks::<2>().0 {
            assert_eq!(pair[0].0, pair[1].0);
            assert!(pair[1].1.duration_since(pair[0].1) >= Duration::from_secs(1));
        }
        let reports = hub.reports.lock().unwrap();
        assert!(reports.iter().any(|(u, _)| u == "error"), "{reports:?}");
        assert!(
            reports.iter().any(|(u, t)| u == "idle" && t == "error"),
            "{reports:?}"
        );
        assert!(
            reports
                .last()
                .is_some_and(|(u, t)| u == "idle" && t == "idle")
        );
        Ok(())
    }

    struct Revoked {
        reject_at: usize,
        calls: Arc<AtomicUsize>,
    }

    impl HubTransport for Revoked {
        fn post(&self, url: &str, bearer: Option<&str>, body: &str) -> Result<HubResponse, String> {
            if self.calls.fetch_add(1, Ordering::Relaxed) + 1 == self.reject_at {
                return Ok(HubResponse {
                    status: 401,
                    body: String::new(),
                });
            }
            AcceptAll::default().post(url, bearer, body)
        }

        fn post_bytes(
            &self,
            url: &str,
            bearer: Option<&str>,
            _headers: &[(&str, String)],
            _body: &[u8],
        ) -> Result<HubResponse, String> {
            self.post(url, bearer, "")
        }
    }

    // Covers: R-AUTH-24 R-AGNT-17 R-AGNT-24
    #[test]
    fn revoked_once_fails_after_local_capture_at_heartbeat_ingest_or_trace_upload()
    -> Result<(), Box<dyn std::error::Error>> {
        for reject_at in 1..=3 {
            let dir = tempfile::TempDir::new()?;
            let source = dir.path().join("projects");
            std::fs::create_dir_all(source.join("work"))?;
            let log = source.join("work/s.jsonl");
            std::fs::write(
                &log,
                concat!(
                    r#"{"type":"assistant","sessionId":"s","timestamp":"2026-12-09T10:00:00Z","message":{"id":"m","model":"claude-opus-4","usage":{"input_tokens":7}}}"#,
                    "\n"
                ),
            )?;
            std::fs::File::open(&log)?.set_modified(std::time::UNIX_EPOCH)?;
            let db = dir.path().join("store.sqlite");
            let config = dir.path().join("config.json");
            std::fs::write(
                &config,
                serde_json::to_vec(&serde_json::json!({
                    "db_path": db, "sources": {"claude_code": {"projects_dirs": [source]}},
                }))?,
            )?;
            let creds = tempfile::NamedTempFile::new_in(dir.path())?;
            std::fs::write(
                creds.path(),
                r#"{"hub_url":"https://hub.example.com","machine_id":"m","machine_secret":"tks_test"}"#,
            )?;
            let calls = Arc::new(AtomicUsize::new(0));
            let result = run_agent_run(
                &[
                    "--once".into(),
                    "--config".into(),
                    config.to_string_lossy().into_owned(),
                    "--credentials".into(),
                    creds.path().to_string_lossy().into_owned(),
                ],
                &|| {
                    Box::new(Revoked {
                        reject_at,
                        calls: Arc::clone(&calls),
                    })
                },
            );
            assert!(
                matches!(
                    result,
                    Err(CliError::AgentAuth(AgentAuthError::ReEnrollRequired))
                ),
                "{result:?}"
            );
            assert_eq!(calls.load(Ordering::Relaxed), reject_at);
            let store = TokonomiStore::open(&db)?;
            assert_eq!(store.list_usage_events(None)?.len(), 1);
            assert_eq!(
                store.list_local_unsynced_events(2)?.len(),
                usize::from(reject_at < 3)
            );
            assert_eq!(store.list_local_unsynced_chunks(2)?.len(), 1);
        }
        Ok(())
    }

    // Covers: R-AUTH-24 R-AGNT-17
    #[test]
    fn revoked_watch_keeps_scanning_without_another_request()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::TempDir::new()?;
        let projects = dir.path().join("projects");
        std::fs::create_dir_all(projects.join("work"))?;
        let calls = Arc::new(AtomicUsize::new(0));
        let client = new_client(Box::new(Revoked {
            reject_at: 1,
            calls: Arc::clone(&calls),
        }))?;
        let sources = SourcesConfig::from([(Tool::ClaudeCode, vec![projects.clone()])]);
        let mut ctx = context(dir.path(), sources, client)?;
        ctx.handle_watch_event(RescanReason::Startup);
        std::fs::write(
            projects.join("work/after.jsonl"),
            concat!(
                r#"{"type":"assistant","sessionId":"after","timestamp":"2026-12-09T10:00:00Z","message":{"id":"after","model":"claude-opus-4","usage":{"input_tokens":9}}}"#,
                "\n"
            ),
        )?;
        ctx.handle_watch_event(RescanReason::Periodic);
        assert_eq!(ctx.store.list_local_unsynced_events(2)?.len(), 1);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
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
                    body: r#"{"collection_policy":{"traces":true,"tools":["claude_code","codex","antigravity"],"exclude_projects":[],"exclude_trace_projects":["/blocked/codex","/blocked/ag"]}}"#.to_owned(),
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
        let mut ctx = context(dir.path(), sources, policy_client(Box::new(ExcludePolicy))?)?;
        ctx.store.commit_local_scan_batch(
            &tokonomi_store::SourceCursor {
                source_path: "/seed".to_owned(),
                ..tokonomi_store::SourceCursor::default()
            },
            &[UsageEvent {
                provider: None,
                billing_observed_us: None,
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
        ctx.collector = Collector::new(&ctx.store)?;
        ctx.collect(None)?;
        ctx.sync_traces(false)?;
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
    fn agent_rejects_missing_or_unknown_subcommand() {
        let missing = run_agent(&[]).unwrap_err().to_string();
        assert!(
            missing.contains("missing `tokonomi agent` subcommand"),
            "{missing}"
        );
        let err = run_agent(&args(&["--bogus"])).unwrap_err().to_string();
        assert!(err.contains("unknown `tokonomi agent` subcommand"), "{err}");
    }
}
