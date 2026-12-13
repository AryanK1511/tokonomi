use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use tokonomi_core::fs::file_identity;
use tokonomi_core::model::{ParseWarning, Tool, UsageEvent};
use tokonomi_core::parsers::codex::is_codex_archived_path;
use tokonomi_store::StoreError;
use tokonomi_store::TokonomiStore;
use tokonomi_store::{SourceCursor, effective_jsonl_cursor};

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

fn collect_files_with_ext(root: &Path, ext: &str) -> Vec<PathBuf> {
    let mut results = Vec::new();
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
    scan_files(store, &source_files(sources, None), hook)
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
    scan_files(store, &source_files(sources, Some(changed_paths)), hook)
}

pub(crate) fn source_files(
    sources: &SourcesConfig,
    changed: Option<&[PathBuf]>,
) -> Vec<(Tool, PathBuf)> {
    let mut files = Vec::new();
    let groups = [
        (Tool::ClaudeCode, &sources.claude_projects_dirs, "jsonl"),
        (Tool::Codex, &sources.codex_sessions_dirs, "jsonl"),
        (Tool::Antigravity, &sources.antigravity_dirs, "db"),
    ];
    let directory = |tool, dir: &Path, ext: &str| {
        collect_files_with_ext(dir, ext)
            .into_iter()
            .map(move |file| (tool, file))
    };
    if let Some(paths) = changed {
        for path in paths.iter().collect::<std::collections::BTreeSet<_>>() {
            let Some((tool, root, ext)) = groups.iter().find_map(|&(tool, roots, ext)| {
                roots
                    .iter()
                    .find(|root| path.starts_with(root))
                    .map(|root| (tool, root, ext))
            }) else {
                continue;
            };
            if path
                .components()
                .skip(root.components().count())
                .any(|c| c == std::path::Component::ParentDir)
                || path
                    .ancestors()
                    .take_while(|p| *p != root)
                    .any(Path::is_symlink)
            {
                continue;
            }
            if path.is_dir() {
                files.extend(directory(tool, path, ext));
            } else if path.is_file() && path.extension().is_some_and(|e| e == ext) {
                files.push((tool, path.clone()));
            }
        }
        files.sort();
        files.dedup();
    } else {
        for (tool, roots, ext) in groups {
            for root in roots {
                files.extend(directory(tool, root, ext));
            }
        }
    }
    files.retain(|(tool, path)| match tool {
        Tool::ClaudeCode => true,
        Tool::Codex => !is_codex_archived_path(path),
        Tool::Antigravity => !path
            .file_name()
            .is_some_and(|n| n == "conversation_summaries.db"),
    });
    files
}

pub(crate) fn scan_files(
    store: &mut TokonomiStore,
    files: &[(Tool, PathBuf)],
    hook: EventHook<'_>,
) -> Result<ScanStats, StoreError> {
    let sc = &mut Scanner { store, hook };
    let mut totals = ScanStats::default();
    for (tool, path) in files {
        totals.merge(match tool {
            Tool::ClaudeCode => scan_claude_file(sc, path)?,
            Tool::Codex => scan_codex_file(sc, path)?,
            Tool::Antigravity => scan_antigravity_db(sc, path)?,
        });
    }
    Ok(totals)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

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
        let sources = SourcesConfig {
            codex_sessions_dirs: vec![root],
            ..SourcesConfig::default()
        };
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
        let sources = SourcesConfig {
            codex_sessions_dirs: vec![root.clone()],
            ..SourcesConfig::default()
        };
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
        let sources = SourcesConfig {
            claude_projects_dirs: vec![dir.path().join("claude")],
            codex_sessions_dirs: vec![dir.path().join("codex")],
            ..SourcesConfig::default()
        };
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
            let (_, tail) = read_jsonl_tail(&resumed, &path)?.unwrap();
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
