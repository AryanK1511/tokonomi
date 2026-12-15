use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use tokonomi_core::blob::ChunkBlobStore;
use tokonomi_core::config::{CapturePolicy, TokonomiConfig};
use tokonomi_core::model::{Tool, UsageEvent};
use tokonomi_integrations::registry::{TraceFormat, trace_format};
use tokonomi_store::{StoreError, TokonomiStore};

use super::{ScanPlan, ScanStats, scan_files};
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
#[derive(Clone, Default, Debug)]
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
        let plan = ScanPlan::collect(sources, changed);
        plan.report_missing(store, sources, policy)?;
        let traces = plan.clone();
        let mut db = store.clone();
        let mut collector = self.clone();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                traces.capture(
                    &mut collector,
                    &mut db,
                    blobs,
                    policy,
                    &|_, _, _| true,
                    &mut |_| {},
                )
            });
            plan.ingest(self, store, sources, &|_, _| true, &mut |_| {})
        })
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
        tracker.record_parent(&session_id, meta.parent_session_id.as_deref());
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

impl ScanPlan {
    pub fn ingest(
        self,
        collector: &mut Collector,
        store: &mut TokonomiStore,
        sources: &SourcesConfig,
        allowed: &dyn Fn(Tool, &Path) -> bool,
        finished: &mut dyn FnMut(Tool),
    ) -> Result<ScanStats, StoreError> {
        self.scan(
            collector,
            store,
            sources,
            &mut |file| file.collector.attribute_batch(file.events),
            allowed,
            finished,
        )
    }

    pub fn tools(&self) -> impl Iterator<Item = Tool> + '_ {
        self.files.iter().map(|(tool, _)| *tool)
    }

    pub fn report_missing(
        &self,
        store: &TokonomiStore,
        sources: &SourcesConfig,
        policy: &CapturePolicy,
    ) -> Result<(), StoreError> {
        if !policy.traces {
            return Ok(());
        }
        // Compare generations before either pass can replace a checkpoint.
        let paths = if self.partial {
            self.files
                .iter()
                .map(|(_, p)| p.to_string_lossy().into_owned())
                .collect()
        } else {
            store.source_paths()?
        };
        for key in paths {
            let path = Path::new(&key);
            let Some((tool, _)) = sources.roots().find(|(t, root)| {
                path.starts_with(root)
                    && trace_format(*t).is_some()
                    && policy.tools.contains(t)
                    && sources.registry.accepts(*t, path)
            }) else {
                continue;
            };
            let Some(previous) = store.get_source_cursor(&key)? else {
                continue;
            };
            if std::fs::metadata(path).is_ok_and(|m| {
                m.len() >= previous.byte_offset
                    && tokonomi_core::fs::file_identity(&m) == previous.file_id
            }) {
                continue;
            }
            if store.get_trace_cursor(&key)?.is_none_or(|t| {
                t.file_id != previous.file_id
                    || t.byte_offset < previous.byte_offset
                    || t.last_meta_idx < previous.last_row_idx
            }) {
                eprintln!("warning: {tool:?} Trace unavailable: source disappeared or rotated");
            }
        }
        Ok(())
    }

    pub fn capture(
        self,
        collector: &mut Collector,
        store: &mut TokonomiStore,
        blobs: &dyn ChunkBlobStore,
        policy: &CapturePolicy,
        allowed: &dyn Fn(Tool, &Path, Option<&str>) -> bool,
        finished: &mut dyn FnMut(Tool),
    ) {
        let mut unresolved = Vec::new();
        // Resolve ancestry independently of usage, including child-first discovery.
        let mut attempt = |tool, path: &Path, project: Option<String>| {
            let check = || allowed(tool, path, project.as_deref());
            if check() {
                capture_trace(store, blobs, policy, project.as_deref(), tool, path, &check);
            }
            finished(tool);
        };
        for (tool, path) in self.files {
            if trace_format(tool).is_none() || !policy.allows_trace_capture(tool, None) {
                continue;
            }
            if !allowed(tool, &path, None) {
                attempt(tool, &path, None);
                continue;
            }
            let project = collector.trace_project(tool, &path);
            if project.is_none() {
                unresolved.push((tool, path));
                continue;
            }
            attempt(tool, &path, project);
        }
        for (tool, path) in unresolved {
            attempt(tool, &path, collector.trace_project(tool, &path));
        }
    }
}

fn capture_trace(
    store: &mut TokonomiStore,
    blobs: &dyn ChunkBlobStore,
    policy: &CapturePolicy,
    project: Option<&str>,
    tool: Tool,
    path: &Path,
    allowed: &dyn Fn() -> bool,
) {
    let Some(format) = trace_format(tool) else {
        return;
    };
    let mut capturer = TraceCapturer::guarded(allowed);
    let now = Timestamp::now();
    let result = if format == TraceFormat::AntigravityDb {
        capturer.capture_antigravity_db(store, blobs, policy, path, project, now)
    } else {
        capturer.capture_jsonl_file(store, blobs, policy, tool, path, project, now)
    };
    if let Err(err) = result {
        eprintln!(
            "warning: {tool:?} Trace unavailable, capture failed for {}: {err}",
            path.display()
        );
    }
}
