use super::{
    AgentRunContext, Capture, CliError, ConfigReloadOutcome, HubClient, RescanReason, ScanPlan,
    Settings, ShutdownSignal, TraceSyncer, agent_sources,
};
use jiff::Timestamp;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use tokonomi_agent::watcher::{
    LiveWatcher, NotifyWatchBackend, SystemWatcherClock, WatcherRunReport,
};

pub(super) const PROGRESS_TICK: Duration = Duration::from_millis(500);

// File changes during backoff coalesce into the retry. Disconnect still stops the worker.
fn wait_for_sync(rx: &mpsc::Receiver<()>, retry: Option<Instant>) -> Option<bool> {
    loop {
        let wait = retry.map_or(PROGRESS_TICK, |at| {
            at.saturating_duration_since(Instant::now())
        });
        match rx.recv_timeout(wait) {
            Ok(()) if retry.is_some_and(|at| Instant::now() < at) => continue,
            Ok(()) => return Some(false),
            Err(mpsc::RecvTimeoutError::Timeout) => return Some(retry.is_none()),
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
        }
    }
}

// A slow pass must neither backpressure its peer nor accumulate copies of the source tree.
fn pass_queue() -> (impl Fn(ScanPlan), impl Iterator<Item = ScanPlan>) {
    let pending = Arc::new(Mutex::new(None::<ScanPlan>));
    let reader = pending.clone();
    let (wake, rx) = mpsc::sync_channel(1);
    let submit = move |plan: ScanPlan| {
        let mut slot = pending.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(queued) = slot.as_mut() {
            queued.merge(plan);
        } else {
            *slot = Some(plan);
            let _ = wake.try_send(());
        }
    };
    let passes = rx.into_iter().filter_map(move |()| {
        reader
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .map(|plan| plan.with_changes(reader.clone()))
    });
    (submit, passes)
}

pub(super) fn watch(
    mut ctx: AgentRunContext,
    shutdown: &ShutdownSignal,
    upload: Option<HubClient>,
) -> Result<WatcherRunReport, CliError> {
    let backend = NotifyWatchBackend::new().map_err(|e| CliError::Args(e.to_string()))?;
    let mut watcher = LiveWatcher::new(
        backend,
        SystemWatcherClock,
        ctx.sources.clone(),
        ctx.watcher_config(),
        Duration::from_millis(50),
    );
    let mut capture = Capture::new(&ctx);
    let mut collector = ctx.collector.clone();
    let mut store = ctx.store.clone();
    let active = ctx.collection.clone();
    let mut config = ctx.config.clone();
    let mut sources = ctx.sources.clone();
    let enrolled = ctx.client.is_some();
    let db = ctx.store.clone();
    let blobs = ctx.blobs.clone();
    let (usage_tx, usage_rx) = pass_queue();
    let (trace_tx, trace_rx) = pass_queue();
    // Signals carry no content. One pending wake is enough to drain all committed rows.
    let (event_tx, event_rx) = mpsc::sync_channel(1);
    let (upload_tx, upload_rx) = mpsc::sync_channel(1);
    std::thread::scope(|scope| {
        let usage = active.clone();
        let events = event_tx.clone();
        scope.spawn(move || {
            for plan in usage_rx {
                usage.begin(&plan, false);
                let result = plan.ingest(
                    &mut collector,
                    &mut store,
                    &usage.settings().sources,
                    &|tool, path| usage.active.read().is_ok_and(|s| s.includes(tool, path)),
                    &mut |tool| {
                        usage.finished(tool, false);
                        if enrolled {
                            let _ = events.try_send(());
                        }
                    },
                );
                if let Err(err) = result {
                    eprintln!("warning: usage ingestion failed: {err}");
                }
                let _ = events.try_send(());
            }
        });
        let traces = active.clone();
        scope.spawn(move || {
            for plan in trace_rx {
                traces.begin(&plan, true);
                capture.run(plan);
                if enrolled {
                    let _ = event_tx.try_send(());
                }
            }
        });
        let uploads = active.clone();
        let mut archive = db.clone();
        scope.spawn(move || {
            let Some(mut client) = upload else { return };
            let mut syncer = TraceSyncer::new(Instant::now());
            syncer.track_progress(uploads.report.clone());
            let mut backfill = true;
            let mut retry = None;
            let mut title_retry = None;
            loop {
                if retry.is_some() {
                    if wait_for_sync(&upload_rx, retry).is_none() {
                        break;
                    }
                } else if let Some(delay) = title_retry.take() {
                    // New trace bytes can interrupt title backoff.
                    if matches!(
                        upload_rx.recv_timeout(delay),
                        Err(mpsc::RecvTimeoutError::Disconnected)
                    ) {
                        break;
                    }
                } else if upload_rx.recv().is_err() {
                    break;
                }
                retry = None;
                if shutdown.is_triggered() {
                    break;
                }
                let settings = uploads.settings();

                let result = syncer.drain_once(
                    &mut archive,
                    blobs.as_ref(),
                    &mut client,
                    &settings.capture,
                    &settings.sync,
                    backfill,
                    Timestamp::now(),
                    &mut std::thread::sleep,
                );
                backfill = false;
                match result {
                    Ok(out) => {
                        if out.stopped {
                            eprintln!("warning: {}", super::AgentAuthError::ReEnrollRequired);
                            break;
                        }
                        title_retry = out.title_retry_after;
                        retry = out.retry_after.map(|delay| Instant::now() + delay);
                        for warning in out.warnings {
                            eprintln!("warning: {warning}");
                        }
                    }
                    Err(err) => eprintln!("warning: trace sync failed: {err}"),
                }
            }
        });
        scope.spawn(move || {
            while let Some(progress_only) = wait_for_sync(&event_rx, ctx.syncer.retry_at()) {
                if !progress_only {
                    ctx.record_local_activity();
                }
                let supported = ctx.client.as_ref().is_some_and(HubClient::supports_titles);
                match ctx.contact(progress_only) {
                    Ok(true)
                        if !progress_only
                            || (!supported
                                && ctx.client.as_ref().is_some_and(HubClient::supports_titles)) =>
                    {
                        let _ = upload_tx.try_send(());
                    }
                    Err(err) => {
                        eprintln!("warning: {err}");
                        break;
                    }
                    Ok(_) => {}
                }
            }
        });
        let result = watcher.run_with_reload(shutdown, |reason| {
            let refreshed = match config.reload_if_changed() {
                ConfigReloadOutcome::Reloaded { .. } => true,
                ConfigReloadOutcome::Unchanged => {
                    config.revision().is_some() && !matches!(reason, RescanReason::FsEvents(_))
                }
                ConfigReloadOutcome::RejectedKeptPrevious { error } => {
                    eprintln!("warning: keeping previous config: {error}");
                    false
                }
            };
            if refreshed {
                sources = agent_sources(config.active());
                if let Ok(mut current) = active.active.write() {
                    *current = Settings {
                        sources: sources.clone(),
                        capture: config.active().capture.clone(),
                        sync: config.active().sync,
                    };
                }
            }
            let changed = match &reason {
                RescanReason::FsEvents(paths) if !refreshed => Some(paths.as_slice()),
                _ => None,
            };
            let plan = ScanPlan::collect(&sources, changed);
            if let Err(err) = plan.report_missing(&db, &sources, &config.active().capture) {
                eprintln!("warning: cannot check source history: {err}");
            }
            trace_tx(plan.clone());
            usage_tx(plan);
            refreshed.then(|| {
                let mut timing = config.active().watcher;
                if enrolled {
                    timing.rescan_interval_secs = timing.rescan_interval_secs.min(300);
                }
                (sources.clone(), timing)
            })
        });
        drop((usage_tx, trace_tx));
        result.map_err(|e| CliError::Args(e.to_string()))
    })
}
