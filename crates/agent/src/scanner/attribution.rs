use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use tokonomi_core::blob::ChunkBlobStore;
use tokonomi_core::config::{CapturePolicy, TokonomiConfig};
use tokonomi_core::model::{Tool, UsageEvent};
use tokonomi_integrations::registry::{TraceFormat, trace_format};
use tokonomi_store::{StoreError, TokonomiStore};

use super::{ScanStats, scan_files, scan_sources_with};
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
        let stats = scan_files(store, sources, changed, &mut |file| {
            for event in file.events {
                self.attribute(event);
            }
            if !policy.traces || trace_format(file.tool).is_none() {
                return;
            }
            // Children can sort before their parents. Resolve their projects before
            // applying exclusions or advancing trace cursors.
            let Some(project) = trace_project(self, file.tool, file.path) else {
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
            let project = trace_project(self, tool, &path);
            capture_trace(store, blobs, policy, project.as_deref(), tool, &path);
        }
        Ok(stats)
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

    fn project(&self, tool: Tool, session: &str) -> Option<&str> {
        self.trackers.get(&tool)?.get(session)
    }

    fn jsonl_project(&mut self, tool: Tool, path: &Path) -> Option<String> {
        let session_id = session_id_for(tool, path);
        let tracker = self.trackers.entry(tool).or_default();
        if let Some(project) = tracker.get(&session_id) {
            return Some(project.to_owned());
        }
        let meta = extract_jsonl_source_metadata(tool, path);
        let parent = meta
            .parent_session_id
            .as_deref()
            .or(meta.session_id.as_deref());
        if let Some(project) = tracker.resolve_for_session(
            &session_id,
            parent,
            meta.cwd.as_deref().map(Path::new),
            &mut self.resolver,
        ) {
            return Some(project);
        }
        let owned = tracker.get(meta.session_id.as_deref()?)?.to_owned();
        tracker.record_session_project(&session_id, owned.clone());
        Some(owned)
    }
}

/// Scans `sources` into the unified store with capture-time Project attribution.
pub fn scan_into_store(
    store: &mut TokonomiStore,
    sources: &SourcesConfig,
) -> Result<ScanStats, StoreError> {
    let mut collector = Collector::new(store)?;
    scan_sources_with(store, sources, &mut |event| collector.attribute(event))
}

fn trace_project(attribution: &mut Collector, tool: Tool, path: &Path) -> Option<String> {
    if trace_format(tool) == Some(TraceFormat::AntigravityDb) {
        attribution
            .project(tool, &session_id_for(tool, path))
            .map(str::to_owned)
    } else {
        attribution.jsonl_project(tool, path)
    }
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
