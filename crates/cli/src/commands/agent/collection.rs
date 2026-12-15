use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};

use jiff::Timestamp;
use tokonomi_agent::{
    scanner::{Collector, ScanPlan},
    trace_capturer::TraceCapturer,
};
use tokonomi_core::{
    blob::ChunkBlobStore,
    config::{CapturePolicy, SyncPolicy},
    model::Tool,
    progress::{CollectionProgress, StageStatus},
};
use tokonomi_integrations::registry::trace_format;
use tokonomi_store::TokonomiStore;

use super::{AgentRunContext, SourcesConfig};

#[derive(Clone)]
pub(super) struct Settings {
    pub sources: SourcesConfig,
    pub capture: CapturePolicy,
    pub sync: SyncPolicy,
}

impl Settings {
    pub(super) fn includes(&self, tool: Tool, path: &Path) -> bool {
        self.sources
            .dirs(tool)
            .iter()
            .any(|dir| path.starts_with(dir))
    }
}

#[derive(Clone)]
pub(super) struct Collection {
    pub active: Arc<RwLock<Settings>>,
    pub report: Arc<Mutex<CollectionProgress>>,
    #[cfg(feature = "hub")]
    pub hub: Option<tokonomi_hub::HubState>,
}

impl Collection {
    pub(super) fn new(settings: Settings) -> Self {
        Self {
            active: Arc::new(RwLock::new(settings)),
            report: Default::default(),
            #[cfg(feature = "hub")]
            hub: None,
        }
    }

    pub(super) fn settings(&self) -> Settings {
        self.active
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn update(&self, change: impl FnOnce(&mut CollectionProgress)) {
        if let Ok(mut report) = self.report.lock() {
            change(&mut report);
            #[cfg(feature = "hub")]
            if let Some(hub) = &self.hub {
                hub.update_local_progress(report.clone());
            }
        }
    }

    pub(super) fn begin(&self, plan: &ScanPlan, capture: bool) {
        let settings = self.settings();
        self.update(|report| {
            let tools = settings.sources.registry.tools();
            report.tools.retain(|tool, _| tools.contains(tool));
            for tool in tools {
                let stage = report.tools.entry(tool).or_default();
                if capture {
                    stage.capture = Default::default();
                } else {
                    stage.usage = Default::default();
                }
                let enabled =
                    settings.capture.tools.contains(&tool) && !settings.sources.disabled(tool);
                let reset = |status: &mut Option<StageStatus>, allowed: bool| {
                    if !allowed {
                        *status = Some(StageStatus::Disabled)
                    } else if matches!(status, None | Some(StageStatus::Disabled)) {
                        *status = Some(StageStatus::Idle)
                    }
                };
                reset(&mut stage.usage_sync, enabled && settings.sync.usage);
                reset(
                    &mut stage.trace_sync,
                    enabled && settings.sync.traces && trace_format(tool).is_some(),
                );
            }
            for tool in plan.tools() {
                let stage = report.tools.entry(tool).or_default();
                if capture {
                    if trace_format(tool).is_some()
                        && settings.capture.allows_trace_capture(tool, None)
                    {
                        stage.capture.total += 1;
                    }
                } else {
                    stage.usage.total += 1;
                }
            }
        });
    }

    pub(super) fn start_usage_sync(&self, queued: &[tokonomi_core::model::UsageEvent]) {
        self.update(|report| {
            for event in queued {
                if let Some(entry) = report.tools.get_mut(&event.tool)
                    && entry.usage_sync != Some(StageStatus::Disabled)
                {
                    entry.usage_sync = Some(StageStatus::Running);
                }
            }
        });
    }

    pub(super) fn finish_usage_sync(&self, status: StageStatus) {
        self.update(|report| {
            for entry in report.tools.values_mut() {
                if entry.usage_sync == Some(StageStatus::Running) {
                    entry.usage_sync = Some(status);
                }
            }
        });
    }

    pub(super) fn finished(&self, tool: Tool, capture: bool) {
        self.update(|report| {
            if let Some(entry) = report.tools.get_mut(&tool) {
                let counts = if capture {
                    &mut entry.capture
                } else {
                    &mut entry.usage
                };
                counts.processed = (counts.processed + 1).min(counts.total);
            }
        });
    }
}

pub(super) struct Capture {
    store: TokonomiStore,
    blobs: Arc<dyn ChunkBlobStore>,
    collector: Collector,
    collection: Collection,
}

impl Capture {
    pub(super) fn new(ctx: &AgentRunContext) -> Self {
        Self {
            store: ctx.store.clone(),
            blobs: ctx.blobs.clone(),
            collector: ctx.collector.clone(),
            collection: ctx.collection.clone(),
        }
    }

    pub(super) fn run(&mut self, plan: ScanPlan) {
        let active = &self.collection;
        let policy = active.settings().capture;
        plan.capture(
            &mut self.collector,
            &mut self.store,
            self.blobs.as_ref(),
            &policy,
            &|tool, path, project| {
                active.active.read().is_ok_and(|s| {
                    s.includes(tool, path) && s.capture.allows_trace_capture(tool, project)
                })
            },
            &mut |tool| active.finished(tool, true),
        );
        if let Err(err) = TraceCapturer::new().sweep_retention(
            &mut self.store,
            self.blobs.as_ref(),
            &active.settings().capture,
            Timestamp::now(),
        ) {
            eprintln!("warning: trace retention sweep failed: {err}");
        }
    }
}
