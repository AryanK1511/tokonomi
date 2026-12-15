use std::collections::{BTreeSet, VecDeque};

use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;

use super::HubStore;
use crate::hub::{ChunkBlobStore, DeletionReport, HubStoreError, TraceDeletion};
use crate::schema::{sessions, trace_chunks};
use crate::traces::{ChunkRow, delete_chunk, load_chunks};

impl HubStore {
    fn target_chunks(
        conn: &mut SqliteConnection,
        target: &TraceDeletion,
    ) -> Result<Vec<ChunkRow>, HubStoreError> {
        use sessions::dsl as se;
        use trace_chunks::dsl as tc;

        let mut direct_chunks: Vec<ChunkRow> = Vec::new();
        let roots: Vec<(String, String, String)> = match target {
            TraceDeletion::Machine { machine_id } => {
                return load_chunks(conn, Some(machine_id), false);
            }
            TraceDeletion::Session {
                machine_id,
                tool,
                session_id,
            } => vec![(
                machine_id.clone(),
                tool.as_str().to_owned(),
                session_id.clone(),
            )],
            TraceDeletion::SessionAnyTool {
                machine_id,
                session_id,
            } => {
                let mut found: BTreeSet<(String, String, String)> = se::sessions
                    .filter(se::machine_id.eq(machine_id))
                    .filter(se::session_id.eq(session_id))
                    .select((se::machine_id, se::tool, se::session_id))
                    .load(conn)?
                    .into_iter()
                    .collect();
                let from_chunks: Vec<(String, String, String)> = tc::trace_chunks
                    .filter(tc::machine_id.eq(machine_id))
                    .filter(tc::session_id.eq(session_id))
                    .select((tc::machine_id, tc::tool, tc::session_id))
                    .distinct()
                    .load(conn)?;
                found.extend(from_chunks);
                found.into_iter().collect()
            }
            TraceDeletion::Project { project } => se::sessions
                .filter(se::project.eq(project))
                .select((se::machine_id, se::tool, se::session_id))
                .union(tc::trace_chunks.filter(tc::project.eq(project)).select((
                    tc::machine_id,
                    tc::tool,
                    tc::session_id,
                )))
                .load(conn)?,
            TraceDeletion::OlderThan { before_us } => {
                let old_sessions: Vec<(String, String, String)> = se::sessions
                    .filter(se::last_event_us.lt(*before_us))
                    .select((se::machine_id, se::tool, se::session_id))
                    .load(conn)?;
                let all_session_keys: BTreeSet<(String, String, String)> = se::sessions
                    .select((se::machine_id, se::tool, se::session_id))
                    .load(conn)?
                    .into_iter()
                    .collect();
                let indexed_old: Vec<ChunkRow> = tc::trace_chunks
                    .filter(tc::indexed_at_us.lt(*before_us))
                    .select(ChunkRow::as_select())
                    .load(conn)?;
                for chunk in indexed_old {
                    let key = (
                        chunk.machine_id.clone(),
                        chunk.tool.clone(),
                        chunk.session_id.clone(),
                    );
                    if !all_session_keys.contains(&key) {
                        direct_chunks.push(chunk);
                    }
                }
                old_sessions
            }
        };

        let mut targets: BTreeSet<(String, String, String)> = BTreeSet::new();
        let mut queue: VecDeque<(String, String, String)> = VecDeque::new();
        for root in roots {
            if targets.insert(root.clone()) {
                queue.push_back(root);
            }
        }
        while let Some((machine_id, tool, session_id)) = queue.pop_front() {
            let children: Vec<String> = se::sessions
                .filter(se::machine_id.eq(&machine_id))
                .filter(se::tool.eq(&tool))
                .filter(se::parent_session_id.eq(&session_id))
                .select(se::session_id)
                .load(conn)?;
            for child in children {
                let key = (machine_id.clone(), tool.clone(), child);
                if targets.insert(key.clone()) {
                    queue.push_back(key);
                }
            }
        }

        let mut seen_chunks: BTreeSet<(String, String, String, i64)> = BTreeSet::new();
        let mut chunks = Vec::new();
        for chunk in direct_chunks {
            let k = (
                chunk.machine_id.clone(),
                chunk.tool.clone(),
                chunk.source_hash.clone(),
                chunk.seq,
            );
            if seen_chunks.insert(k) {
                chunks.push(chunk);
            }
        }
        for (machine_id, tool, session_id) in &targets {
            let matched = tc::trace_chunks
                .filter(tc::machine_id.eq(machine_id))
                .filter(tc::tool.eq(tool))
                .filter(tc::session_id.eq(session_id))
                .select(ChunkRow::as_select())
                .load(conn)?;
            for chunk in matched {
                let k = (
                    chunk.machine_id.clone(),
                    chunk.tool.clone(),
                    chunk.source_hash.clone(),
                    chunk.seq,
                );
                if seen_chunks.insert(k) {
                    chunks.push(chunk);
                }
            }
        }
        Ok(chunks)
    }

    pub fn delete_traces(
        &self,
        blobs: &dyn ChunkBlobStore,
        target: &TraceDeletion,
    ) -> Result<DeletionReport, HubStoreError> {
        let mut conn = self.conn()?;
        let chunks = Self::target_chunks(&mut conn, target)?;
        let mut report = DeletionReport::default();
        let mut sessions_deleted: BTreeSet<(String, String, String)> = BTreeSet::new();
        for c in &chunks {
            delete_chunk(&mut conn, blobs, c)?;
            report.chunks_deleted += 1;
            sessions_deleted.insert((c.machine_id.clone(), c.tool.clone(), c.session_id.clone()));
        }
        report.sessions_deleted = u64::try_from(sessions_deleted.len()).unwrap_or(u64::MAX);
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::{LocalFsBlobStore, SearchFilter};
    use crate::{NewLocalTraceChunk, TokonomiStore, TraceCursor};
    use tokonomi_core::model::{TokenCounts, Tool, sha256_hex};
    use tokonomi_core::trace::{blob_key, encode_chunk};

    // Covers: R-STOR-36, R-API-16
    #[test]
    fn project_deletion_includes_trace_only_roots_and_descendants()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let mut local = TokonomiStore::open(&dir.path().join("db.sqlite"))?;
        let machine = local.local_machine_id()?;
        let blobs = LocalFsBlobStore::new(dir.path());
        let tool = Tool::ClaudeCode;
        let encoded =
            encode_chunk(br#"{"type":"user","message":{"role":"user","content":"marigold"}}"#)?;
        for (session, project) in [
            ("parent", Some("remove")),
            ("child", None),
            ("other", Some("keep")),
        ] {
            let source_hash = sha256_hex(session.as_bytes());
            let key = blob_key(&machine, tool, &source_hash, 0);
            blobs.put(&key, &encoded.compressed)?;
            local.commit_local_trace_batch(
                &TraceCursor {
                    source_path: session.into(),
                    source_hash: source_hash.clone(),
                    next_seq: 1,
                    ..Default::default()
                },
                &[NewLocalTraceChunk {
                    tool,
                    session_id: session.into(),
                    source_hash,
                    seq: 0,
                    blob_key: key,
                    sha256: encoded.sha256.clone(),
                    compressed_bytes: u64::try_from(encoded.compressed.len())?,
                    parser_version: 1,
                    captured_at_us: 1,
                    project: project.map(str::to_owned),
                }],
            )?;
        }
        let hub = HubStore::from_store(local);
        hub.ingest_events(
            &machine,
            &[serde_json::from_value(serde_json::json!({
                "event_id": "e1", "tool": tool, "model": "test", "session_id": "child",
                "is_subagent": true, "parent_session_id": "parent",
                "timestamp": "2026-01-01T00:00:00Z", "tokens": TokenCounts::default()
            }))?],
        )?;
        let sessions = hub.list_sessions(None)?;
        let usage = hub.list_usage_events(&machine)?;
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session_id, "child");
        assert_eq!(hub.index_pending(&blobs, 2)?.indexed, 3);
        let chunks = hub.list_trace_chunks(None)?;
        let report = hub.delete_traces(
            &blobs,
            &TraceDeletion::Project {
                project: "remove".into(),
            },
        )?;
        assert_eq!((report.sessions_deleted, report.chunks_deleted), (2, 2));
        for chunk in chunks {
            assert_eq!(blobs.exists(&chunk.blob_key)?, chunk.session_id == "other");
        }
        let hits = hub.search_traces("marigold", &SearchFilter::default(), 10)?;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].session_id, "other");
        assert_eq!(hub.list_trace_chunks(None)?.len(), 1);
        assert_eq!(hub.list_sessions(None)?, sessions);
        assert_eq!(hub.list_usage_events(&machine)?, usage);
        Ok(())
    }
}
