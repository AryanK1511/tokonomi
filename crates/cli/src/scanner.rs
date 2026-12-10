use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use tokonomi_core::model::ParseWarning;
use tokonomi_core::parsers::claude::{
    ClaudeParseContext, is_claude_subagent_path, parse_claude_bytes,
};
use tokonomi_core::parsers::codex::{CodexCheckpoint, is_codex_archived_path, parse_codex_bytes};
use tokonomi_store::antigravity_reader::read_antigravity_conversation_db;
use tokonomi_store::error::StoreError;
use tokonomi_store::store::{LocalStore, SourceCursor, effective_jsonl_cursor};

use crate::config::SourcesConfig;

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

fn scan_claude_file(store: &mut LocalStore, path: &Path) -> Result<ScanStats, StoreError> {
    let meta = std::fs::metadata(path)?;
    let size = meta.len();
    let file_id = file_identity(&meta);
    let source_path = path.to_string_lossy().into_owned();
    let saved = store.get_cursor(&source_path)?;
    let cursor = effective_jsonl_cursor(&source_path, saved.as_ref(), file_id.as_deref(), size);

    if saved.is_some()
        && cursor.byte_offset == size
        && saved.as_ref().map(|s| s.byte_offset) == Some(size)
        && saved.as_ref().and_then(|s| s.file_id.as_deref()) == cursor.file_id.as_deref()
    {
        return Ok(ScanStats::default());
    }

    let bytes = std::fs::read(path)?;
    let ctx = claude_context_for_path(path);
    let parsed = parse_claude_bytes(&bytes, cursor.byte_offset, &ctx);
    let updated_cursor = SourceCursor {
        byte_offset: parsed.next_offset,
        ..cursor
    };
    store.commit_scan_batch(&parsed.events, &updated_cursor)?;

    Ok(ScanStats {
        files_scanned: 1,
        events_upserted: u64::try_from(parsed.events.len()).unwrap_or(u64::MAX),
        warnings: parsed.warnings,
    })
}

fn scan_codex_file(store: &mut LocalStore, path: &Path) -> Result<ScanStats, StoreError> {
    if is_codex_archived_path(path) {
        return Ok(ScanStats::default());
    }

    let meta = std::fs::metadata(path)?;
    let size = meta.len();
    let file_id = file_identity(&meta);
    let source_path = path.to_string_lossy().into_owned();
    let saved = store.get_cursor(&source_path)?;
    let cursor = effective_jsonl_cursor(&source_path, saved.as_ref(), file_id.as_deref(), size);

    if saved.is_some()
        && cursor.byte_offset == size
        && saved.as_ref().map(|s| s.byte_offset) == Some(size)
        && saved.as_ref().and_then(|s| s.file_id.as_deref()) == cursor.file_id.as_deref()
    {
        return Ok(ScanStats::default());
    }

    let checkpoint: CodexCheckpoint = match cursor.checkpoint_json.as_deref() {
        Some(raw) => serde_json::from_str(raw).unwrap_or_default(),
        None => CodexCheckpoint::default(),
    };

    let bytes = std::fs::read(path)?;
    let parsed = parse_codex_bytes(&bytes, cursor.byte_offset, checkpoint);
    let checkpoint_json = Some(serde_json::to_string(&parsed.checkpoint)?);
    let updated_cursor = SourceCursor {
        byte_offset: parsed.next_offset,
        checkpoint_json,
        ..cursor
    };
    store.commit_scan_batch(&parsed.events, &updated_cursor)?;

    Ok(ScanStats {
        files_scanned: 1,
        events_upserted: u64::try_from(parsed.events.len()).unwrap_or(u64::MAX),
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

fn scan_antigravity_db(store: &mut LocalStore, db_path: &Path) -> Result<ScanStats, StoreError> {
    if db_path.file_name().and_then(|n| n.to_str()) == Some("conversation_summaries.db") {
        return Ok(ScanStats::default());
    }

    let meta = std::fs::metadata(db_path)?;
    let file_id = file_identity(&meta);
    let source_path = db_path.to_string_lossy().into_owned();
    let saved = store.get_cursor(&source_path)?;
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
    store.commit_scan_batch(&result.events, &updated_cursor)?;

    Ok(ScanStats {
        files_scanned: 1,
        events_upserted: u64::try_from(result.events.len()).unwrap_or(u64::MAX),
        warnings: result.warnings,
    })
}

pub fn scan_sources(
    store: &mut LocalStore,
    sources: &SourcesConfig,
) -> Result<ScanStats, StoreError> {
    let mut totals = ScanStats::default();

    if let Some(ref claude_dir) = sources.claude_projects_dir {
        for path in collect_files_with_ext(claude_dir, "jsonl") {
            totals.merge(scan_claude_file(store, &path)?);
        }
    }

    if let Some(ref codex_dir) = sources.codex_sessions_dir {
        for path in collect_files_with_ext(codex_dir, "jsonl") {
            if !is_codex_archived_path(&path) {
                totals.merge(scan_codex_file(store, &path)?);
            }
        }
    }

    for ag_dir in &sources.antigravity_dirs {
        for path in collect_files_with_ext(ag_dir, "db") {
            totals.merge(scan_antigravity_db(store, &path)?);
        }
    }

    Ok(totals)
}

pub fn scan_paths(
    store: &mut LocalStore,
    sources: &SourcesConfig,
    changed_paths: &[PathBuf],
) -> Result<ScanStats, StoreError> {
    let mut totals = ScanStats::default();
    let unique_paths: BTreeSet<&PathBuf> = changed_paths.iter().collect();

    for path in unique_paths {
        if !path.exists() {
            continue;
        }
        if let Some(ref claude_dir) = sources.claude_projects_dir {
            if path.starts_with(claude_dir) {
                if path.is_dir() {
                    for file in collect_files_with_ext(path, "jsonl") {
                        totals.merge(scan_claude_file(store, &file)?);
                    }
                } else if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                    totals.merge(scan_claude_file(store, path)?);
                }
                continue;
            }
        }

        if let Some(ref codex_dir) = sources.codex_sessions_dir {
            if path.starts_with(codex_dir) {
                if path.is_dir() {
                    for file in collect_files_with_ext(path, "jsonl") {
                        if !is_codex_archived_path(&file) {
                            totals.merge(scan_codex_file(store, &file)?);
                        }
                    }
                } else if path.extension().and_then(|e| e.to_str()) == Some("jsonl")
                    && !is_codex_archived_path(path)
                {
                    totals.merge(scan_codex_file(store, path)?);
                }
                continue;
            }
        }

        if sources
            .antigravity_dirs
            .iter()
            .any(|dir| path.starts_with(dir))
        {
            if path.is_dir() {
                for file in collect_files_with_ext(path, "db") {
                    totals.merge(scan_antigravity_db(store, &file)?);
                }
            } else if path.extension().and_then(|e| e.to_str()) == Some("db") {
                totals.merge(scan_antigravity_db(store, path)?);
            }
        }
    }

    Ok(totals)
}
