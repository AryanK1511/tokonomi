use crate::config::SourcesConfig;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokonomi_core::inventory::{IntegrationError, IntegrationStatus};
use tokonomi_core::model::{ParseWarning, Tool, UsageEvent};
use tokonomi_integrations::registry::{Batch, Registry};
use tokonomi_store::{StoreError, TokonomiStore};

mod attribution;
mod repair;
pub use attribution::{Collector, agent_sources, scan_into_store};
pub type EventHook<'a> = &'a mut dyn FnMut(&mut UsageEvent);

struct ScannedFile<'a> {
    collector: &'a mut Collector,
    pub events: &'a mut [UsageEvent],
}

struct Scanner<'a> {
    collector: &'a mut Collector,
    store: &'a mut TokonomiStore,
    hook: &'a mut dyn FnMut(ScannedFile<'_>),
    allowed: &'a dyn Fn(Tool, &Path) -> bool,
    deferred: Vec<(Tool, PathBuf, Batch)>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ScanStats {
    pub files_scanned: u64,
    pub events_upserted: u64,
    pub warnings: Vec<ParseWarning>,
}

impl ScanStats {
    fn merge(&mut self, other: Self) {
        self.files_scanned = self.files_scanned.saturating_add(other.files_scanned);
        self.events_upserted = self.events_upserted.saturating_add(other.events_upserted);
        self.warnings.extend(other.warnings);
    }
}

impl Scanner<'_> {
    fn scan_file(
        &mut self,
        registry: &Registry,
        tool: Tool,
        path: &Path,
    ) -> Result<Option<ScanStats>, StoreError> {
        // Archive readers must find their original path-only checkpoints. New readers
        // can share a directory without consuming each other's offsets or decoder state.
        let source = path.to_string_lossy();
        let key = if tool.archive_format().is_some() {
            source.to_string()
        } else {
            format!("{}:{source}", tool.as_str())
        };
        let mut saved = self.store.get_source_cursor(&key)?;
        if let Some(cursor) = &mut saved {
            cursor.source_path = source.into_owned();
        }
        let mut batch = match registry.read(tool, path, saved.as_ref()) {
            Ok(Some(batch)) => batch,
            Ok(None) => {
                self.collector.checked(Some(0));
                return Ok(Some(ScanStats::default()));
            }
            Err(_) => {
                self.collector.checked(None);
                return Ok(None);
            }
        };
        if !self.collector.unresolved.is_empty()
            && batch.events.iter().any(|e| {
                self.collector
                    .unresolved
                    .contains(&(tool, e.session_id.clone()))
            })
        {
            self.collector.checked(None);
            return Ok(None);
        }
        if registry.manifest(tool).is_some() && !batch.warnings.is_empty() {
            // Report record locations locally without logging a filename, field or raw value.
            for warning in batch.warnings.iter().take(10) {
                if let Some(line) = warning.line {
                    eprintln!("warning: {tool:?}: invalid mapped usage record at line {line}");
                }
            }
            if batch.warnings.len() > 10 {
                eprintln!(
                    "warning: {tool:?}: {} more invalid records",
                    batch.warnings.len() - 10
                );
            }
        }
        let stats = ScanStats {
            files_scanned: 1,
            events_upserted: u64::try_from(batch.events.len()).unwrap_or(u64::MAX),
            warnings: std::mem::take(&mut batch.warnings),
        };
        let changed = !batch.events.is_empty() || saved.as_ref() != Some(&batch.cursor);
        batch.cursor.source_path = key;
        // Defer children until their parent projects are known.
        if !self.collector.live
            && batch
                .events
                .iter()
                .any(|e| e.is_subagent && e.project.is_none())
        {
            self.collector.remember_ancestry(&batch.events);
            self.deferred.push((tool, path.to_owned(), batch));
        } else {
            self.commit(tool, path, batch, changed)?;
        }
        Ok(Some(stats))
    }

    fn commit(
        &mut self,
        tool: Tool,
        path: &Path,
        mut batch: Batch,
        changed: bool,
    ) -> Result<(), StoreError> {
        if !(self.allowed)(tool, path) {
            self.collector.checked(None);
            return Ok(());
        }
        (self.hook)(ScannedFile {
            collector: self.collector,
            events: &mut batch.events,
        });
        let inserted = if changed {
            self.store
                .commit_local_scan_batch_if(&batch.cursor, &batch.events, || {
                    (self.allowed)(tool, path)
                })?
        } else {
            0
        };
        self.collector.checked(Some(inserted));
        Ok(())
    }
}

#[derive(Debug, Default, Clone)]
pub struct ScanPlan {
    partial: bool,
    incoming: Option<Arc<Mutex<Option<ScanPlan>>>>,
    files: Vec<(Tool, PathBuf)>,
    failed: BTreeSet<Tool>,
}

impl ScanPlan {
    /// Only the in-flight pass sees this slot. A queued full rescan stays queued.
    pub fn with_changes(mut self, incoming: Arc<Mutex<Option<ScanPlan>>>) -> Self {
        if !self.partial {
            self.incoming = Some(incoming);
        }
        self
    }

    // Drain one batch at each boundary. Always take the next historical file
    // before checking the slot again, even if the live log never goes quiet.
    fn work(self) -> impl Iterator<Item = (Tool, PathBuf, bool)> {
        let mut files = self.files.into_iter().peekable();
        let mut live = Vec::new().into_iter();
        let mut poll = false;
        std::iter::from_fn(move || {
            if poll
                && files.peek().is_some()
                && let Some(slot) = &self.incoming
                && let Some(plan) = slot
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take_if(|p| p.partial && p.failed.is_empty())
            {
                live = plan.files.into_iter();
            }
            if let Some((tool, path)) = live.next() {
                poll = false;
                return Some((tool, path, true));
            }
            poll = true;
            files.next().map(|(tool, path)| (tool, path, false))
        })
    }

    /// Keep at most one pending pass. A complete rescan supersedes earlier paths.
    pub fn merge(&mut self, newer: Self) {
        if !newer.partial {
            *self = newer;
            return;
        }
        self.failed.extend(newer.failed);
        self.files.extend(newer.files);
        self.prioritize();
    }

    fn visit(&mut self, registry: &Registry, id: Tool, root: &Path, start: &Path) {
        let Ok(relative) = start.strip_prefix(root) else {
            return;
        };
        if relative
            .components()
            .any(|c| c == std::path::Component::ParentDir)
            || start
                .ancestors()
                .take_while(|p| *p != root)
                .any(Path::is_symlink)
        {
            return;
        }
        let mut pending = vec![start.to_path_buf()];
        while let Some(path) = pending.pop() {
            let meta = match std::fs::metadata(&path) {
                Ok(m) => m,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => {
                    self.failed.insert(id);
                    continue;
                }
            };
            if meta.is_file() && registry.accepts(id, &path) {
                self.files.push((id, path));
            } else if meta.is_dir() {
                let Ok(entries) = std::fs::read_dir(&path) else {
                    self.failed.insert(id);
                    continue;
                };
                for entry in entries {
                    let Ok(entry) = entry else {
                        self.failed.insert(id);
                        continue;
                    };
                    match entry.file_type() {
                        Ok(kind) if kind.is_dir() || kind.is_file() => pending.push(entry.path()),
                        Err(_) => {
                            self.failed.insert(id);
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    pub fn collect(sources: &SourcesConfig, changed: Option<&[PathBuf]>) -> Self {
        let mut found = Self {
            partial: changed.is_some(),
            ..Self::default()
        };
        for (tool, root) in sources.roots() {
            if let Some(paths) = changed {
                for path in paths {
                    // SQLite commits can change only the write-ahead log until checkpoint.
                    if let Some(ext @ ("db" | "sqlite")) = path
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .and_then(|ext| ext.strip_suffix("-wal"))
                    {
                        found.visit(&sources.registry, tool, root, &path.with_extension(ext));
                    } else {
                        found.visit(&sources.registry, tool, root, path);
                    }
                }
            } else {
                found.visit(&sources.registry, tool, root, root);
            }
        }
        found.prioritize();
        found
    }

    fn prioritize(&mut self) {
        self.files.sort_unstable();
        self.files.dedup();
        // Stable sort retains Tool and path order when timestamps tie.
        self.files.sort_by_cached_key(|(_, path)| {
            std::cmp::Reverse(path.metadata().and_then(|m| m.modified()).ok())
        });
    }
}
pub fn scan_sources(
    store: &mut TokonomiStore,
    sources: &SourcesConfig,
) -> Result<ScanStats, StoreError> {
    scan_sources_with(store, sources, &mut |_| {})
}

pub fn scan_sources_with(
    store: &mut TokonomiStore,
    sources: &SourcesConfig,
    hook: EventHook<'_>,
) -> Result<ScanStats, StoreError> {
    scan_events(store, sources, None, hook)
}

pub fn scan_paths(
    store: &mut TokonomiStore,
    sources: &SourcesConfig,
    changed_paths: &[PathBuf],
) -> Result<ScanStats, StoreError> {
    scan_paths_with(store, sources, changed_paths, &mut |_| {})
}

pub fn scan_paths_with(
    store: &mut TokonomiStore,
    sources: &SourcesConfig,
    changed_paths: &[PathBuf],
    hook: EventHook<'_>,
) -> Result<ScanStats, StoreError> {
    scan_events(store, sources, Some(changed_paths), hook)
}

fn scan_events(
    store: &mut TokonomiStore,
    sources: &SourcesConfig,
    changed: Option<&[PathBuf]>,
    hook: EventHook<'_>,
) -> Result<ScanStats, StoreError> {
    scan_files(
        &mut Collector::default(),
        store,
        sources,
        changed,
        &mut |file| {
            for event in file.events {
                hook(event);
            }
        },
    )
}

fn scan_files(
    collector: &mut Collector,
    store: &mut TokonomiStore,
    sources: &SourcesConfig,
    changed: Option<&[PathBuf]>,
    hook: &mut dyn FnMut(ScannedFile<'_>),
) -> Result<ScanStats, StoreError> {
    ScanPlan::collect(sources, changed).scan(
        collector,
        store,
        sources,
        hook,
        &|_, _| true,
        &mut |_| {},
    )
}

impl ScanPlan {
    fn scan(
        mut self,
        collector: &mut Collector,
        store: &mut TokonomiStore,
        sources: &SourcesConfig,
        hook: &mut dyn FnMut(ScannedFile<'_>),
        allowed: &dyn Fn(Tool, &Path) -> bool,
        finished: &mut dyn FnMut(Tool),
    ) -> Result<ScanStats, StoreError> {
        let partial = self.partial;
        let mut failed = std::mem::take(&mut self.failed);
        if let Some(scan) = &collector.initial_scan {
            scan.discovered(self.files.len());
        }
        collector.prepare_projects(store, &self.files, allowed, true)?;
        collector.unresolved.clear();
        let mut sc = Scanner {
            collector,
            store,
            hook,
            allowed,
            deferred: Vec::new(),
        };
        let mut totals = ScanStats::default();
        let mut visited = BTreeSet::new();
        let mut blocked = BTreeSet::new();
        let mut unresolved = BTreeSet::new();
        // Schedule repairs in the same newest-first pass as ordinary files, so
        // progress and live updates keep moving throughout a long upgrade.
        let eligible: BTreeSet<_> = self.files.iter().collect();
        let mut repairs = BTreeMap::new();
        for repair in sc.store.pending_repairs()? {
            let tool = repair.tool;
            if sources.disabled(tool) {
                continue;
            }
            if !partial
                && repair
                    .paths
                    .iter()
                    .all(|p| eligible.contains(&(tool, p.clone())) && allowed(tool, p))
            {
                let group = Arc::new(repair);
                for path in &group.paths {
                    repairs.insert(path.clone(), Arc::clone(&group));
                }
            } else {
                blocked.extend(repair.paths);
                sc.collector.unresolved.insert((tool, repair.session));
                unresolved.insert(tool);
                failed.insert(tool);
            }
        }
        for (tool, path, live) in self.work() {
            if let Some(group) = repairs.remove(&path) {
                for sibling in &group.paths {
                    repairs.remove(sibling);
                }
                if let Some(n) = sc.repair(&sources.registry, tool, &group.session, &group.paths)? {
                    let inserted = u64::try_from(n).unwrap_or_default();
                    totals.events_upserted += inserted;
                    totals.files_scanned += 1;
                    visited.insert(tool);
                    if !live {
                        sc.collector.checked(Some(inserted));
                        finished(tool);
                    }
                    continue;
                }
                blocked.extend(group.paths.iter().cloned());
                sc.collector
                    .unresolved
                    .insert((tool, group.session.clone()));
                unresolved.insert(tool);
                failed.insert(tool);
            }
            if blocked.contains(&path) || !allowed(tool, &path) {
                if !live {
                    sc.collector.checked(None);
                    finished(tool);
                }
                continue;
            }
            // The initial snapshot counts only sources discovered at startup.
            let pending = sc.deferred.len();
            sc.collector.live = live;
            let result = sc.scan_file(&sources.registry, tool, &path);
            sc.collector.live = false;
            if let Some(stats) = result? {
                totals.merge(stats);
                visited.insert(tool);
            } else {
                failed.insert(tool);
            }
            if !live && pending == sc.deferred.len() {
                finished(tool);
            }
        }

        for (tool, path, batch) in std::mem::take(&mut sc.deferred) {
            sc.commit(tool, &path, batch, true)?;
            finished(tool);
        }
        let previous: BTreeMap<_, _> = store
            .local_inventory()?
            .into_iter()
            .map(|item| (item.id, item))
            .collect();
        let mut inventory = Vec::new();
        let now = jiff::Timestamp::now().as_microsecond();
        for id in sources.registry.tools() {
            if partial
                && !visited.contains(&id)
                && !failed.contains(&id)
                && let Some(last) = previous.get(&id)
            {
                inventory.push(last.clone());
                continue;
            }
            let Some(mut item) = sources.registry.inventory(id, false) else {
                continue;
            };
            item.last_success_us = previous.get(&id).and_then(|v| v.last_success_us);
            if sources.disabled(id) {
                item.status = IntegrationStatus::Disabled;
            } else if failed.contains(&id) {
                item.status = IntegrationStatus::Error;
                let repair = unresolved.contains(&id);
                item.error = Some(if repair {
                    IntegrationError::UnresolvedRepair
                } else {
                    IntegrationError::SourceUnavailable
                });
                totals.warnings.push(ParseWarning {
                    line: None,
                    message: if repair {
                        format!("{}: unresolved usage repair", id.as_str())
                    } else {
                        format!("{}: source unavailable", id.as_str())
                    },
                });
            } else if visited.contains(&id) {
                item.status = IntegrationStatus::Detected;
                item.last_success_us = Some(now);
            } else if sources.dirs(id).iter().any(|dir| dir.is_dir()) {
                item.status = IntegrationStatus::Detected;
            }
            inventory.push(item);
        }
        for rejected in sources.registry.rejected() {
            let message = format!("{rejected}: invalid integration definition");
            if !partial {
                eprintln!("warning: {message}");
            }
            totals.warnings.push(ParseWarning {
                line: None,
                message,
            });
        }
        store.set_inventory(&store.local_machine_id()?, &inventory)?;
        Ok(totals)
    }
}

#[cfg(test)]
fn source_files(sources: &SourcesConfig, changed: Option<&[PathBuf]>) -> Vec<(Tool, PathBuf)> {
    ScanPlan::collect(sources, changed).files
}

#[cfg(test)]
mod antigravity;

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::Write;

    // Covers: R-AGNT-5 R-INT-3
    #[test]
    fn sqlite_wal_notifications_scan_only_the_affected_database() -> std::io::Result<()> {
        let tmp = tempfile::tempdir()?;
        for (id, name) in [("opencode", "opencode.db"), ("warp", "warp.sqlite")] {
            let tool = Tool::literal(id);
            let db = tmp.path().join(name);
            File::create(&db)?;
            File::create(tmp.path().join("opencode-beta.db"))?;
            let wal = tmp.path().join(format!("{name}-wal"));
            let sources = SourcesConfig::from([(tool, vec![tmp.path().to_owned()])]);
            for paths in [vec![wal.clone()], vec![wal, db.clone()]] {
                assert_eq!(
                    source_files(&sources, Some(&paths)),
                    vec![(tool, db.clone())]
                );
            }
        }
        Ok(())
    }

    #[test]
    fn changed_sources_filter_and_deduplicate_directory_and_file_events() -> std::io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("codex");
        let archive = root.join("archived_sessions");
        std::fs::create_dir_all(&archive)?;
        let active = root.join("active.jsonl");
        let outside = tmp.path().join("disabled.jsonl");
        let mut paths = vec![
            root.clone(),
            active.clone(),
            active.clone(),
            archive.join("old.jsonl"),
            outside.clone(),
            root.join("other.txt"),
        ];
        for path in &paths[1..] {
            std::fs::write(path, "{}")?;
        }
        paths.push(root.join("missing.jsonl"));
        paths.push(root.join("../disabled.jsonl"));
        let sources = SourcesConfig::from([(tokonomi_core::model::Tool::Codex, vec![root])]);
        assert_eq!(
            source_files(&sources, Some(&paths)),
            vec![(Tool::Codex, active)]
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn configured_symlink_root_allows_only_real_descendants() -> std::io::Result<()> {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir()?;
        let target = tmp.path().join("drive/sessions");
        std::fs::create_dir_all(&target)?;
        let root = tmp.path().join("sessions");
        symlink(&target, &root)?;
        let active = root.join("active.jsonl");
        let outside = tmp.path().join("drive/outside.jsonl");
        std::fs::write(&active, "{}")?;
        std::fs::write(&outside, "{}")?;
        let link = root.join("link.jsonl");
        let linked_dir = root.join("linked");
        symlink(&outside, &link)?;
        symlink(tmp.path().join("drive"), &linked_dir)?;
        let sources =
            SourcesConfig::from([(tokonomi_core::model::Tool::Codex, vec![root.clone()])]);
        let expected = vec![(Tool::Codex, active.clone())];
        assert_eq!(source_files(&sources, None), expected);
        assert_eq!(
            source_files(&sources, Some(std::slice::from_ref(&root))),
            expected
        );
        let paths = [
            active,
            link,
            linked_dir.join("outside.jsonl"),
            linked_dir,
            root.join("../outside.jsonl"),
        ];
        assert_eq!(source_files(&sources, Some(&paths)), expected);
        Ok(())
    }

    #[test]
    fn resumed_scans_preserve_offset_ids_and_codex_checkpoints()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let sources = SourcesConfig::from([
            (
                tokonomi_core::model::Tool::ClaudeCode,
                vec![dir.path().join("claude")],
            ),
            (
                tokonomi_core::model::Tool::Codex,
                vec![dir.path().join("codex")],
            ),
        ]);
        let mut resumed = TokonomiStore::open_in_memory()?;
        let mut full = TokonomiStore::open_in_memory()?;
        let mut incremental = TokonomiStore::open_in_memory()?;
        for (tool, prefix, record) in [
            (
                "claude",
                "{}",
                r#"{"type":"assistant","message":{"model":"m","usage":{"input_tokens":1}}}"#,
            ),
            (
                "codex",
                r#"{"type":"session_meta","payload":{"id":"s"}}"#,
                r#"{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":1}}}}"#,
            ),
        ] {
            let folder = dir.path().join(tool);
            std::fs::create_dir(&folder)?;
            let path = folder.join("session.jsonl");
            let mut file = File::create(&path)?;
            write!(file, "{prefix}\n{record}")?;
            assert_eq!(scan_sources(&mut resumed, &sources)?.events_upserted, 0);
            writeln!(file)?;
            let mut seen = Vec::new();
            let stats = scan_paths_with(
                &mut incremental,
                &sources,
                std::slice::from_ref(&path),
                &mut |event| seen.push(event.tool),
            )?;
            assert_eq!(stats.events_upserted, 1);
            assert_eq!(seen.len(), 1);
            let (_, tail) = tokonomi_integrations::read_jsonl_tail(
                &path,
                resumed.get_source_cursor(&path.to_string_lossy())?.as_ref(),
            )?
            .unwrap();
            assert_eq!(tail, format!("{record}\n").as_bytes());
            assert_eq!(scan_sources(&mut resumed, &sources)?.events_upserted, 1);
            assert_eq!(scan_sources(&mut resumed, &sources)?.files_scanned, 0);
        }
        assert_eq!(scan_sources(&mut full, &sources)?.events_upserted, 2);
        assert_eq!(
            incremental.list_local_unsynced_events(10)?,
            full.list_local_unsynced_events(10)?
        );
        assert_eq!(
            resumed.list_local_unsynced_events(10)?,
            full.list_local_unsynced_events(10)?
        );
        Ok(())
    }
}
