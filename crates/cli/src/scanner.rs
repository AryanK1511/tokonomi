use std::collections::BTreeSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use tokonomi_core::model::{ParseWarning, UsageEvent};
use tokonomi_core::parsers::claude::{
    ClaudeParseContext, is_claude_subagent_path, parse_claude_tail,
};
use tokonomi_core::parsers::codex::{CodexCheckpoint, is_codex_archived_path, parse_codex_bytes};
use tokonomi_store::antigravity_reader::read_antigravity_conversation_db;
use tokonomi_store::error::StoreError;
use tokonomi_store::store::{SourceCursor, effective_jsonl_cursor};
use tokonomi_store::unified::TokonomiStore;

use crate::config::SourcesConfig;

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

fn claude_context_for_path(path: &Path) -> ClaudeParseContext {
    let path_is_subagent = is_claude_subagent_path(path);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown")
        .to_owned();
    let fallback_session_id = if path_is_subagent {
        path.parent()
            .and_then(Path::parent)
            .and_then(Path::file_name)
            .and_then(|s| s.to_str())
            .map(str::to_owned)
            .unwrap_or_else(|| stem.clone())
    } else {
        stem.clone()
    };
    let fallback_subagent_id = if path_is_subagent { Some(stem) } else { None };
    ClaudeParseContext {
        path_is_subagent,
        fallback_session_id,
        fallback_subagent_id,
    }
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

fn scan_claude_file(sc: &mut Scanner<'_>, path: &Path) -> Result<ScanStats, StoreError> {
    let Some((cursor, bytes)) = read_jsonl_tail(sc.store, path)? else {
        return Ok(ScanStats::default());
    };
    let ctx = claude_context_for_path(path);
    let parsed = parse_claude_tail(&bytes, cursor.byte_offset, &ctx);
    let updated_cursor = SourceCursor {
        byte_offset: parsed.next_offset,
        ..cursor
    };
    let parsed_count = u64::try_from(parsed.events.len()).unwrap_or(u64::MAX);
    sc.commit(parsed.events, &updated_cursor)?;

    Ok(ScanStats {
        files_scanned: 1,
        events_upserted: parsed_count,
        warnings: parsed.warnings,
    })
}

fn scan_codex_file(sc: &mut Scanner<'_>, path: &Path) -> Result<ScanStats, StoreError> {
    if is_codex_archived_path(path) {
        return Ok(ScanStats::default());
    }

    let Some((cursor, bytes)) = read_jsonl_tail(sc.store, path)? else {
        return Ok(ScanStats::default());
    };
    let checkpoint: CodexCheckpoint = match cursor.checkpoint_json.as_deref() {
        Some(raw) => serde_json::from_str(raw).unwrap_or_default(),
        None => CodexCheckpoint::default(),
    };

    let parsed = parse_codex_bytes(&bytes, 0, checkpoint);
    let checkpoint_json = Some(serde_json::to_string(&parsed.checkpoint)?);
    let updated_cursor = SourceCursor {
        byte_offset: cursor.byte_offset + parsed.next_offset,
        checkpoint_json,
        ..cursor
    };
    let parsed_count = u64::try_from(parsed.events.len()).unwrap_or(u64::MAX);
    sc.commit(parsed.events, &updated_cursor)?;

    Ok(ScanStats {
        files_scanned: 1,
        events_upserted: parsed_count,
        warnings: parsed.warnings,
    })
}

fn find_summaries_db(db_path: &Path) -> Option<PathBuf> {
    if let Some(candidate) = db_path
        .parent()
        .and_then(Path::parent)
        .map(|p| p.join("conversation_summaries.db"))
    {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if let Some(candidate) = db_path
        .parent()
        .map(|p| p.join("conversation_summaries.db"))
    {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn scan_antigravity_db(sc: &mut Scanner<'_>, db_path: &Path) -> Result<ScanStats, StoreError> {
    if db_path.file_name().and_then(|n| n.to_str()) == Some("conversation_summaries.db") {
        return Ok(ScanStats::default());
    }

    let meta = std::fs::metadata(db_path)?;
    let file_id = file_identity(&meta);
    let source_path = db_path.to_string_lossy().into_owned();
    let saved = sc.store.get_source_cursor(&source_path)?;
    let last_row_idx = saved.as_ref().and_then(|c| c.last_row_idx);
    let summaries = find_summaries_db(db_path);

    let result = read_antigravity_conversation_db(db_path, summaries.as_deref(), last_row_idx)?;
    let next_idx = if result.next_row_idx >= 0 {
        Some(result.next_row_idx)
    } else {
        last_row_idx
    };

    if result.events.is_empty() && next_idx == last_row_idx && saved.is_some() {
        return Ok(ScanStats {
            files_scanned: 1,
            events_upserted: 0,
            warnings: result.warnings,
        });
    }

    let updated_cursor = SourceCursor {
        source_path,
        file_id,
        byte_offset: 0,
        last_row_idx: next_idx,
        checkpoint_json: None,
    };
    let result_count = u64::try_from(result.events.len()).unwrap_or(u64::MAX);
    sc.commit(result.events, &updated_cursor)?;

    Ok(ScanStats {
        files_scanned: 1,
        events_upserted: result_count,
        warnings: result.warnings,
    })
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
