use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use tokonomi_core::blob::ChunkBlobStore;
use tokonomi_core::config::{CapturePolicy, TokonomiConfig};
use tokonomi_core::model::{Tool, UsageEvent};
use tokonomi_integrations::registry::{TraceFormat, trace_format};
use tokonomi_store::{StoreError, TokonomiStore};

use super::{ScanStats, scan_files};
use crate::config::{SourcesConfig, home_dir, resolve_sources};
use crate::project::{ProjectResolver, SessionProjectTracker};
use crate::trace_capturer::TraceCapturer;
use crate::trace_source::{extract_jsonl_source_metadata, session_id_for};

pub fn agent_sources(config: &TokonomiConfig) -> SourcesConfig {
    resolve_sources(
        &config.sources,
        &home_dir().unwrap_or_else(|| PathBuf::from(".")),
    )
}

/// Attributes each Usage Event and trace source to a Project at capture time, letting
/// subagent sessions without a cwd inherit their parent session's Project.
#[derive(Default, Debug)]
pub struct Collector {
    resolver: ProjectResolver,
    trackers: BTreeMap<Tool, SessionProjectTracker>,
}

impl Collector {
    pub fn new(store: &TokonomiStore) -> Result<Self, StoreError> {
        let mut trackers = BTreeMap::<Tool, SessionProjectTracker>::new();
        let local = store.local_machine_id()?;
        for session in store.list_sessions(Some(&local))? {
            let tracker = trackers.entry(session.tool).or_default();
            tracker.record_parent(&session.session_id, session.parent_session_id.as_deref());
            if let (Some(project), None) = (session.project, tracker.get(&session.session_id)) {
                tracker.record_session_project(&session.session_id, project);
            }
        }
        Ok(Self {
            resolver: ProjectResolver::new(home_dir()),
            trackers,
        })
    }

    pub fn scan_and_capture(
        &mut self,
        store: &mut TokonomiStore,
        sources: &SourcesConfig,
        changed: Option<&[PathBuf]>,
        blobs: &dyn ChunkBlobStore,
        policy: &CapturePolicy,
    ) -> Result<ScanStats, StoreError> {
        let mut unresolved = Vec::new();
        let stats = scan_files(self, store, sources, changed, &mut |file| {
            file.collector.attribute_batch(file.events);
            if !policy.traces || trace_format(file.tool).is_none() {
                return;
            }
            // Children can sort before their parents. Resolve their projects before
            // applying exclusions or advancing trace cursors.
            let Some(project) = file.collector.trace_project(file.tool, file.path) else {
                unresolved.push((file.tool, file.path.to_owned()));
                return;
            };
            capture_trace(
                file.store,
                blobs,
                policy,
                Some(&project),
                file.tool,
                file.path,
            );
        })?;
        for (tool, path) in unresolved {
            let project = self.trace_project(tool, &path);
            capture_trace(store, blobs, policy, project.as_deref(), tool, &path);
        }
        Ok(stats)
    }

    pub(super) fn remember_ancestry(&mut self, events: &[UsageEvent]) {
        for event in events {
            let tracker = self.trackers.entry(event.tool).or_default();
            tracker.record_parent(&event.session_id, event.parent_session_id.as_deref());
            if let Some(project) = self
                .resolver
                .resolve(event.project.as_deref().map(Path::new))
            {
                tracker.record_session_project(&event.session_id, project);
            }
        }
    }

    fn attribute_batch(&mut self, events: &mut [UsageEvent]) {
        // A SQLite snapshot can contain parent and child sessions in either order.
        for event in events.iter_mut().filter(|event| event.project.is_some()) {
            self.attribute(event);
        }
        for event in events.iter_mut().filter(|event| event.project.is_none()) {
            self.attribute(event);
        }
    }

    fn attribute(&mut self, event: &mut UsageEvent) {
        let cwd = event.project.take();
        event.project = self
            .trackers
            .entry(event.tool)
            .or_default()
            .resolve_for_session(
                &event.session_id,
                event.parent_session_id.as_deref(),
                cwd.as_deref().map(Path::new),
                &mut self.resolver,
            );
    }

    fn trace_project(&mut self, tool: Tool, path: &Path) -> Option<String> {
        let tracker = self.trackers.entry(tool).or_default();
        if trace_format(tool) == Some(TraceFormat::AntigravityDb) {
            return tracker.get(&session_id_for(tool, path)).map(str::to_owned);
        }
        let meta = extract_jsonl_source_metadata(tool, path);
        let session_id = meta.session_id_for(tool, path);
        if let Some(project) = tracker.get(&session_id) {
            return Some(project.to_owned());
        }
        tracker.resolve_for_session(
            &session_id,
            meta.parent_session_id.as_deref(),
            meta.cwd.as_deref().map(Path::new),
            &mut self.resolver,
        )
    }
}

/// Scans `sources` into the unified store with capture-time Project attribution.
pub fn scan_into_store(
    store: &mut TokonomiStore,
    sources: &SourcesConfig,
) -> Result<ScanStats, StoreError> {
    let mut collector = Collector::new(store)?;
    scan_files(&mut collector, store, sources, None, &mut |file| {
        file.collector.attribute_batch(file.events)
    })
}

fn capture_trace(
    store: &mut TokonomiStore,
    blobs: &dyn ChunkBlobStore,
    policy: &CapturePolicy,
    project: Option<&str>,
    tool: Tool,
    path: &Path,
) {
    let Some(format) = trace_format(tool) else {
        return;
    };
    let mut capturer = TraceCapturer::new();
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
