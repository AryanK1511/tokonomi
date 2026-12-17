use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};
use tokonomi_core::{
    blob::ChunkBlobStore,
    model::{Tool, TraceFormat, sha256_hex},
    trace::{ClaudeTitles, TraceTitle, decode_chunk},
};
use tokonomi_store::{StoreError, TokonomiStore};

#[derive(Default)]
pub(crate) struct TitlePass {
    indexes: BTreeMap<PathBuf, BTreeMap<String, Option<TraceTitle>>>,
}

fn codex_index(path: &Path) -> BTreeMap<String, Option<TraceTitle>> {
    let mut titles = BTreeMap::new();
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return titles;
    }
    let Ok(file) = std::fs::File::open(path) else {
        return titles;
    };
    let mut reader = BufReader::new(file);
    let mut bytes = Vec::new();
    loop {
        bytes.clear();
        if reader.read_until(b'\n', &mut bytes).is_err() {
            return BTreeMap::new();
        }
        if bytes.is_empty() {
            break;
        }
        // A truncated final rename could otherwise make an older entry look current.
        if !bytes.ends_with(b"\n") {
            return BTreeMap::new();
        }
        if bytes.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let row = serde_json::from_slice::<serde_json::Value>(&bytes).unwrap_or_default();
        let Some(id) = row["id"].as_str() else {
            // The damaged row could supersede any earlier entry. Keep saved titles
            // intact and only apply complete entries that follow it.
            titles.clear();
            continue;
        };
        let name = row["thread_name"].as_str();
        let title = name.and_then(|text| TraceTitle::new(text, true));
        if title.is_some() || name == Some("") {
            titles.insert(id.to_owned(), title);
        } else {
            titles.remove(id);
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
            if codex {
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
                if allowed(project) {
                    store.record_title(
                        &chunk.machine_id,
                        tool,
                        &chunk.source_hash,
                        chunk.seq,
                        title.as_ref(),
                    )?;
                }
            } else {
                let Some(raw) = blobs.get(&chunk.blob_key)? else {
                    continue;
                };
                if sha256_hex(&raw) != chunk.sha256 {
                    continue;
                }
                let decoded = decode_chunk(&raw)?;
                let (manual, generated) = store.previous_title(&chunk)?;
                let mut state = ClaudeTitles { manual, generated };
                if !state.apply(&decoded, &chunk.session_id) {
                    store.mark_title_scanned(&chunk)?;
                } else if allowed(project) {
                    store.record_claude_title(
                        &chunk,
                        state.current().as_ref(),
                        state.generated.as_deref(),
                    )?;
                }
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

    // Covers: R-TITLE-2
    #[test]
    fn malformed_rename_does_not_replay_an_older_name() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("session_index.jsonl");
        let first = r#"{"id":"cx","thread_name":"Old"}"#;
        let valid = r#"{"id":"other","thread_name":"Unrelated"}"#;
        for broken in [
            r#"{"id":"cx","thread_name":false}"#,
            r#"{"id":"cx","thread_name":"\u0000"}"#,
            "{",
        ] {
            std::fs::write(&path, format!("{first}\n{broken}\n{valid}\n"))?;
            let titles = codex_index(&path);
            assert!(!titles.contains_key("cx"));
            assert_eq!(titles["other"], TraceTitle::new("Unrelated", true));
        }
        Ok(())
    }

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
