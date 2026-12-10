use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use tokonomi_agent::auth::{HubClient, HubTransport, default_credentials_path, load_credentials};
use tokonomi_agent::lifecycle::collect_agent_status;
use tokonomi_agent::project::{ProjectResolver, SessionProjectTracker};
use tokonomi_agent::service::{ServiceInstaller, ServicePlatform, ServiceSpec};
use tokonomi_agent::syncer::{EventSyncer, SyncOutcome, SystemJitterRng};
use tokonomi_agent::trace_shipper::TraceShipper;
use tokonomi_agent::watcher::{
    LiveWatcher, NotifyWatchBackend, RescanReason, ShutdownSignal, SystemWatcherClock,
};
use tokonomi_core::model::Tool;
use tokonomi_core::parsers::codex::is_codex_archived_path;
use tokonomi_store::store::LocalStore;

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

    fn ship(&mut self, backfill: bool) {
        let Some(client) = self.client.as_mut() else {
            return;
        };
        let Some(policy) = client.policy().cloned() else {
            return;
        };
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
            if let Ok(out) = self.shipper.ship_jsonl_file(
                &mut self.store,
                client,
                tool,
                &path,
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
                if let Ok(out) = self.shipper.ship_antigravity_db(
                    &mut self.store,
                    client,
                    &db,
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
    let report = watcher
        .run(&ShutdownSignal::new(), |reason| {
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
