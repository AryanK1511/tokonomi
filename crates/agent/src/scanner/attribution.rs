use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use tokonomi_core::blob::ChunkBlobStore;
use tokonomi_core::config::{CapturePolicy, TokonomiConfig};
use tokonomi_core::model::{Tool, UsageEvent};
use tokonomi_integrations::history;
use tokonomi_integrations::registry::{TraceFormat, trace_format};
use tokonomi_store::{StoreError, TokonomiStore};

use super::{ScanPlan, ScanStats, scan_files};
use crate::config::{SourcesConfig, home_dir, resolve_sources};
use crate::project::{ProjectResolver, SessionProjectTracker};
use crate::trace_capturer::TraceCapturer;
use crate::trace_source::{extract_jsonl_source_metadata, session_id_for};

// Project lookup also reads the source header. Skip it before opening a completed archive.
fn unchanged_archive(store: &TokonomiStore, path: &Path, usage: bool) -> bool {
    if !history::compressed(path) {
        return false;
    }
    let Ok(Some(id)) = path.metadata().and_then(|m| history::snapshot_id(path, &m)) else {
        return false;
    };
    let key = path.to_string_lossy();
    if usage {
        store
            .get_source_cursor(&key)
            .ok()
            .flatten()
            .is_some_and(|c| c.file_id == Some(id))
    } else {
        store
            .get_trace_cursor(&key)
            .ok()
            .flatten()
            .is_some_and(|c| {
                c.file_id == Some(id)
                    && (c.byte_offset > 0 || c.last_row_idx.is_some() || c.last_meta_idx.is_some())
            })
    }
}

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
    pub(super) live: bool,
    pub(super) unresolved: BTreeSet<(Tool, String)>,
    pub(super) initial_scan: Option<tokonomi_core::scan::InitialScan>,
    initial_machine: Option<String>,
    observed: Option<BTreeSet<(Tool, PathBuf)>>,
    trackers: BTreeMap<Tool, SessionProjectTracker>,
}

impl Collector {
    pub fn new(store: &TokonomiStore) -> Result<Self, StoreError> {
        Ok(Self {
            resolver: ProjectResolver::new(home_dir()),
            initial_machine: Some(store.local_machine_id()?),
            observed: Some(BTreeSet::new()),
            ..Self::default()
        })
    }

    pub(super) fn prepare_projects(
        &mut self,
        store: &TokonomiStore,
        files: &[(Tool, PathBuf)],
        allowed: &dyn Fn(Tool, &Path) -> bool,
        reconcile: bool,
    ) -> Result<(), StoreError> {
        let Some(observed) = &mut self.observed else {
            return Ok(());
        };
        for source @ (tool, path) in files {
            if !matches!(*tool, Tool::Codex | Tool::ClaudeCode)
                || observed.contains(source)
                || !allowed(*tool, path)
                || unchanged_archive(store, path, reconcile)
            {
                continue;
            }
            let meta = extract_jsonl_source_metadata(*tool, path);
            if let Some(cwd) = meta.cwd {
                self.resolver
                    .observe_checkout(Path::new(&cwd), meta.origin.as_deref());
            }
            if meta.session_id.is_some() {
                observed.insert(source.clone());
            }
        }
        if let Some(local) = &self.initial_machine {
            if reconcile {
                store
                    .reconcile_local_projects(|path| self.resolver.stored_worktree_origin(path))?;
            }
            for session in store.list_sessions(Some(local))? {
                let tracker = self.trackers.entry(session.tool).or_default();
                tracker.record_parent(&session.session_id, session.parent_session_id.as_deref());
                if let Some(project) = session.project {
                    let project = self
                        .resolver
                        .stored_worktree_origin(&project)
                        .unwrap_or(project);
                    tracker.record_session_project(&session.session_id, project);
                }
            }
            self.initial_machine = None;
        }
        Ok(())
    }

    pub(super) fn checked(&self, inserted: Option<u64>) {
        if !self.live
            && let Some(scan) = &self.initial_scan
        {
            scan.checked(inserted);
        }
    }

    pub fn report_initial_scan(&mut self, scan: tokonomi_core::scan::InitialScan) {
        self.initial_scan = Some(scan);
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
        let result = self.scan(
            collector,
            store,
            sources,
            &mut |file| file.collector.attribute_batch(file.events),
            allowed,
            finished,
        );
        if let Some(scan) = collector.initial_scan.take() {
            scan.finish(result.is_ok());
        }
        result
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
                if let Ok(Some(id)) = history::snapshot_id(path, &m) {
                    return previous.file_id.as_ref() == Some(&id);
                }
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
        let selected = |tool, path: &Path| {
            policy.allows_trace_capture(tool, None) && allowed(tool, path, None)
        };
        if let Err(err) = collector.prepare_projects(store, &self.files, &selected, false) {
            eprintln!("warning: cannot load projects for trace capture: {err}");
        }
        let mut unresolved = Vec::new();
        // Resolve ancestry independently of usage, including child-first discovery.
        let attempt = |store: &mut TokonomiStore, tool, path: &Path, project: Option<String>| {
            let check = || allowed(tool, path, project.as_deref());
            if check() {
                capture_trace(store, blobs, policy, project.as_deref(), tool, path, &check);
            }
        };
        for (tool, path, live) in self.work() {
            if trace_format(tool).is_none() || !policy.allows_trace_capture(tool, None) {
                continue;
            }
            if allowed(tool, &path, None) && !unchanged_archive(store, &path, false) {
                let project = collector.trace_project(tool, &path);
                if !live && project.is_none() {
                    unresolved.push((tool, path));
                    continue;
                }
                attempt(store, tool, &path, project);
            }
            if !live {
                finished(tool);
            }
        }
        for (tool, path) in unresolved {
            attempt(store, tool, &path, collector.trace_project(tool, &path));
            finished(tool);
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn initial_progress_counts_committed_events_once_including_deferred_files()
    -> Result<(), Box<dyn std::error::Error>> {
        use tokonomi_core::scan::{InitialScan, ScanStatus};
        let dir = tempfile::tempdir()?;
        let sources = SourcesConfig::from([(Tool::Codex, vec![dir.path().to_owned()])]);
        let blobs = tokonomi_core::blob::LocalFsBlobStore::new(dir.path());
        let mut policy = tokonomi_integrations::config::default_capture();
        policy.traces = false;
        let mut store = TokonomiStore::open_in_memory()?;
        let child =
            r#"{"type":"session_meta","payload":{"id":"child","parent_thread_id":"parent"}}"#;
        let usage = r#"{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":3}}}}"#;
        for name in ["a.jsonl", "b.jsonl"] {
            fs::write(dir.path().join(name), format!("{child}\n{usage}\n"))?;
        }
        for expected in [1, 0] {
            let scan = InitialScan::default();
            assert!(scan.snapshot().is_none());
            scan.start();
            let mut collector = Collector::new(&store)?;
            collector.report_initial_scan(scan.clone());
            collector.scan_and_capture(&mut store, &sources, None, &blobs, &policy)?;
            let state = scan.snapshot().ok_or("missing progress")?;
            assert_eq!(state.status, ScanStatus::Complete);
            assert_eq!((state.checked_files, state.total_files), (2, 2));
            assert_eq!(state.imported_events, expected);
            assert_eq!(state.skipped_files, 0);
        }
        Ok(())
    }

    #[test]
    fn missing_checkouts_use_rollout_origins_and_git_registrations_without_a_manager()
    -> Result<(), Box<dyn std::error::Error>> {
        let home = tempfile::tempdir()?;
        let root = home.path();
        let repo = root.join("main");
        let registration = repo.join(".git/worktrees/unrelated-id");
        let removed = root.join("somewhere/task");
        let pruned = root.join("elsewhere/task");
        let unknown = root.join("unknown/task");
        fs::create_dir_all(&registration)?;
        fs::write(
            repo.join(".git/config"),
            "[remote \"origin\"]\nurl = git@GitHub.com:team/app.git\n",
        )?;
        fs::write(
            registration.join("gitdir"),
            removed.join(".git").to_string_lossy().as_bytes(),
        )?;
        let logs = root.join("logs");
        fs::create_dir(&logs)?;
        let write = |id: &str, cwd: &Path, url: Option<&str>| {
            let header = serde_json::json!({"type":"session_meta","payload":{"id":id,"cwd":cwd,"git":{"repository_url":url}}});
            let usage = r#"{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":3}}}}"#;
            fs::write(
                logs.join(format!("{id}.jsonl")),
                format!("{header}\n{usage}\n"),
            )
        };
        write("a", &removed.join("src"), None)?;
        write(
            "b",
            &pruned,
            Some("https://user:password@GITHUB.com:443/team/app.git"),
        )?;
        write("c", &unknown, None)?;
        let sources = SourcesConfig::from([(Tool::Codex, vec![logs.clone()])]);
        let mut store = TokonomiStore::open_in_memory()?;
        let scan = |store: &mut TokonomiStore| {
            let mut collector = Collector::new(store)?;
            collector.resolver = ProjectResolver::new(Some(root.to_owned()));
            scan_files(&mut collector, store, &sources, None, &mut |file| {
                file.collector.attribute_batch(file.events)
            })
        };
        scan(&mut store)?;
        let sessions = store.list_sessions(None)?;
        assert_eq!(sessions[0].project.as_deref(), Some("~/somewhere/task/src"));
        assert_eq!(sessions[1].project.as_deref(), Some("github.com/team/app"));
        write("z", &repo, None)?;
        scan(&mut store)?;
        let sessions = store.list_sessions(None)?;
        assert_eq!(sessions.len(), 4);
        for i in [0, 1, 3] {
            assert_eq!(sessions[i].project.as_deref(), Some("github.com/team/app"));
        }
        assert_eq!(sessions[2].project.as_deref(), Some("~/unknown/task"));
        assert_eq!(scan(&mut store)?.events_upserted, 0);
        assert_eq!(store.list_sessions(None)?, sessions);
        Ok(())
    }
}
