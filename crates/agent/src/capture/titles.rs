use serde::Deserialize;
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};
use tokonomi_core::{
    blob::ChunkBlobStore,
    model::{Tool, TraceFormat, sha256_hex},
    trace::{TraceTitle, decode_chunk},
};
use tokonomi_store::{StoreError, TokonomiStore};

#[derive(Default)]
pub(crate) struct TitlePass {
    indexes: BTreeMap<PathBuf, BTreeMap<String, TraceTitle>>,
}

fn codex_index(path: &Path) -> BTreeMap<String, TraceTitle> {
    #[derive(Deserialize)]
    struct Entry {
        id: String,
        thread_name: String,
    }
    let mut titles = BTreeMap::new();
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return titles;
    }
    let Ok(file) = std::fs::File::open(path) else {
        return titles;
    };
    for bytes in BufReader::new(file).split(b'\n').map_while(Result::ok) {
        if let Ok(entry) = serde_json::from_slice::<Entry>(&bytes)
            && let Some(title) = TraceTitle::new(&entry.thread_name, true)
        {
            titles.insert(entry.id, title);
        }
    }
    titles
}

impl TitlePass {
    pub(crate) fn collect(
        &mut self,
        store: &TokonomiStore,
        blobs: &dyn ChunkBlobStore,
        tool: Tool,
        path: &Path,
        allowed: &dyn Fn(Option<&str>) -> bool,
    ) -> Result<(), StoreError> {
        let Some(cursor) = store.get_trace_cursor(&path.to_string_lossy())? else {
            return Ok(());
        };
        let codex = match tool.archive_format() {
            Some(TraceFormat::CodexJsonl) => true,
            Some(TraceFormat::ClaudeJsonl) => false,
            _ => return Ok(()),
        };
        for chunk in store.title_candidates(tool, &cursor.source_hash, codex)? {
            let project = chunk.project.as_deref();
            if !allowed(project) {
                continue;
            }
            let title = if codex {
                let Some(home) = path
                    .ancestors()
                    .find(|p| {
                        matches!(
                            p.file_name().and_then(|n| n.to_str()),
                            Some("sessions" | "archived_sessions")
                        )
                    })
                    .and_then(Path::parent)
                else {
                    continue;
                };
                let index = home.join("session_index.jsonl");
                let titles = self
                    .indexes
                    .entry(index)
                    .or_insert_with_key(|p| codex_index(p));
                let Some(title) = titles.get(&chunk.session_id) else {
                    continue;
                };
                if store.chunk_title(&chunk)?.as_ref() == Some(title) {
                    continue;
                }
                Some(title.clone())
            } else {
                let Some(raw) = blobs.get(&chunk.blob_key)? else {
                    continue;
                };
                if sha256_hex(&raw) != chunk.sha256 {
                    continue;
                }
                TraceTitle::from_claude(&decode_chunk(&raw)?, &chunk.session_id)
            };
            if allowed(project) {
                store.record_title(
                    &chunk.machine_id,
                    tool,
                    &chunk.source_hash,
                    chunk.seq,
                    title.as_ref(),
                )?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trace_capturer::TraceCapturer;
    use tokonomi_core::blob::LocalFsBlobStore;

    // Covers: R-LFT-11 R-SYNC-1 R-PASS-8
    #[test]
    fn backfill_respects_exclusions_renames_and_retention() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = tempfile::tempdir()?;
        let db = dir.path().join("store.sqlite");
        let mut store = TokonomiStore::open(&db)?;
        let blobs = LocalFsBlobStore::new(dir.path());
        let now = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(1);
        let capture = tokonomi_integrations::config::default_capture();
        let sessions = dir.path().join("sessions");
        std::fs::create_dir(&sessions)?;
        let index = dir.path().join("session_index.jsonl");
        std::fs::write(&index, "{\"id\":\"cx\",\"thread_name\":\"First\"}\n")?;
        for (tool, id, raw, expected) in [
            (
                Tool::ClaudeCode,
                "cc",
                r#"{"type":"custom-title","sessionId":"cc","customTitle":"Second"}"#,
                "Second",
            ),
            (
                Tool::Codex,
                "cx",
                r#"{"type":"session_meta","payload":{"id":"cx"}}"#,
                "First",
            ),
        ] {
            let path = sessions.join(format!("{id}.jsonl"));
            std::fs::write(&path, format!("{raw}\n"))?;
            TraceCapturer::new()
                .capture_jsonl_file(&mut store, &blobs, &capture, tool, &path, None, now)?;
            let key = (store.local_machine_id()?, tool, id.to_owned());
            TitlePass::default().collect(&store, &blobs, tool, &path, &|_| false)?;
            assert!(!store.trace_titles()?.contains_key(&key));
            TitlePass::default().collect(&store, &blobs, tool, &path, &|_| true)?;
            assert_eq!(TokonomiStore::open(&db)?.trace_titles()?[&key], expected);
            let cursor = store.get_trace_cursor(&path.to_string_lossy())?.unwrap();
            assert!(
                store
                    .title_candidates(tool, &cursor.source_hash, false)?
                    .is_empty()
            );
            if tool == Tool::Codex {
                std::fs::write(&index, "{\"id\":\"cx\",\"thread_name\":\"Rename\"}\n")?;
                TitlePass::default().collect(&store, &blobs, tool, &path, &|_| true)?;
                assert_eq!(store.trace_titles()?[&key], "Rename");
            }
        }
        store.purge_expired_local_traces(&blobs, i64::MAX)?;
        assert!(store.trace_titles()?.is_empty());
        Ok(())
    }
}
