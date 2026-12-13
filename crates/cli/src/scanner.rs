use std::collections::BTreeSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use tokonomi_core::model::{ParseWarning, UsageEvent};
use tokonomi_core::parsers::codex::is_codex_archived_path;
use tokonomi_store::error::StoreError;
use tokonomi_store::store::{SourceCursor, effective_jsonl_cursor};
use tokonomi_store::unified::TokonomiStore;

use crate::config::SourcesConfig;

mod antigravity;
mod attribution;
mod claude;
mod codex;

use antigravity::scan_antigravity_db;
pub(crate) use attribution::{ProjectAttribution, agent_sources, scan_into_store};
use claude::scan_claude_file;
use codex::scan_codex_file;

pub type EventHook<'a> = &'a mut dyn FnMut(&mut UsageEvent);

struct Scanner<'a> {
    store: &'a mut TokonomiStore,
    hook: EventHook<'a>,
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

#[cfg(unix)]
fn file_identity(meta: &std::fs::Metadata) -> Option<String> {
    use std::os::unix::fs::MetadataExt as _;
    Some(format!("{}:{}", meta.dev(), meta.ino()))
}

#[cfg(not(unix))]
fn file_identity(_meta: &std::fs::Metadata) -> Option<String> {
    None
}

impl Scanner<'_> {
    fn commit(
        &mut self,
        mut events: Vec<UsageEvent>,
        cursor: &SourceCursor,
    ) -> Result<(), StoreError> {
        for event in &mut events {
            (self.hook)(event);
        }
        self.store
            .commit_local_scan_batch(cursor, &events)
            .map(|_| ())
    }
}

pub(crate) fn collect_files_with_ext(root: &Path, ext: &str) -> Vec<PathBuf> {
    let mut results = Vec::new();
    if !root.exists() {
        return results;
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        children.sort();
        for path in children {
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() && path.extension().and_then(|e| e.to_str()) == Some(ext) {
                results.push(path);
            }
        }
    }
    results.sort();
    results
}

fn read_jsonl_tail(
    store: &TokonomiStore,
    path: &Path,
) -> Result<Option<(SourceCursor, Vec<u8>)>, StoreError> {
    let mut file = File::open(path)?;
    let meta = file.metadata()?;
    let size = meta.len();
    let file_id = file_identity(&meta);
    let source_path = path.to_string_lossy().into_owned();
    let saved = store.get_source_cursor(&source_path)?;
    let cursor = effective_jsonl_cursor(&source_path, saved.as_ref(), file_id.as_deref(), size);

    if cursor.byte_offset == size && saved.as_ref() == Some(&cursor) {
        return Ok(None);
    }

    file.seek(SeekFrom::Start(cursor.byte_offset))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(Some((cursor, bytes)))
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
    let sc = &mut Scanner { store, hook };
    let mut totals = ScanStats::default();

    for claude_dir in &sources.claude_projects_dirs {
        for path in collect_files_with_ext(claude_dir, "jsonl") {
            totals.merge(scan_claude_file(sc, &path)?);
        }
    }

    for codex_dir in &sources.codex_sessions_dirs {
        for path in collect_files_with_ext(codex_dir, "jsonl") {
            if !is_codex_archived_path(&path) {
                totals.merge(scan_codex_file(sc, &path)?);
            }
        }
    }

    for ag_dir in &sources.antigravity_dirs {
        for path in collect_files_with_ext(ag_dir, "db") {
            totals.merge(scan_antigravity_db(sc, &path)?);
        }
    }

    Ok(totals)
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
    let sc = &mut Scanner { store, hook };
    let mut totals = ScanStats::default();
    let unique_paths: BTreeSet<&PathBuf> = changed_paths.iter().collect();

    for path in unique_paths {
        if !path.exists() {
            continue;
        }
        if sources
            .claude_projects_dirs
            .iter()
            .any(|dir| path.starts_with(dir))
        {
            if path.is_dir() {
                for file in collect_files_with_ext(path, "jsonl") {
                    totals.merge(scan_claude_file(sc, &file)?);
                }
            } else if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                totals.merge(scan_claude_file(sc, path)?);
            }
            continue;
        }

        if sources
            .codex_sessions_dirs
            .iter()
            .any(|dir| path.starts_with(dir))
        {
            if path.is_dir() {
                for file in collect_files_with_ext(path, "jsonl") {
                    if !is_codex_archived_path(&file) {
                        totals.merge(scan_codex_file(sc, &file)?);
                    }
                }
            } else if path.extension().and_then(|e| e.to_str()) == Some("jsonl")
                && !is_codex_archived_path(path)
            {
                totals.merge(scan_codex_file(sc, path)?);
            }
            continue;
        }

        if sources
            .antigravity_dirs
            .iter()
            .any(|dir| path.starts_with(dir))
        {
            if path.is_dir() {
                for file in collect_files_with_ext(path, "db") {
                    totals.merge(scan_antigravity_db(sc, &file)?);
                }
            } else if path.extension().and_then(|e| e.to_str()) == Some("db") {
                totals.merge(scan_antigravity_db(sc, path)?);
            }
        }
    }

    Ok(totals)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn resumed_scans_preserve_offset_ids_and_codex_checkpoints()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let sources = SourcesConfig {
            claude_projects_dirs: vec![dir.path().join("claude")],
            codex_sessions_dirs: vec![dir.path().join("codex")],
            ..SourcesConfig::default()
        };
        let mut resumed = TokonomiStore::open_in_memory()?;
        let mut full = TokonomiStore::open_in_memory()?;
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
            let (_, tail) = read_jsonl_tail(&resumed, &path)?.unwrap();
            assert_eq!(tail, format!("{record}\n").as_bytes());
            assert_eq!(scan_sources(&mut resumed, &sources)?.events_upserted, 1);
            assert_eq!(scan_sources(&mut resumed, &sources)?.files_scanned, 0);
        }
        assert_eq!(scan_sources(&mut full, &sources)?.events_upserted, 2);
        assert_eq!(
            resumed.list_local_unsynced_events(10)?,
            full.list_local_unsynced_events(10)?
        );
        Ok(())
    }
}
