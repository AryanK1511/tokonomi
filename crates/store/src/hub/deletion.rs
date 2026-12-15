use std::collections::{BTreeSet, VecDeque};

use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;

use super::HubStore;
use super::indexing::delete_chunk_docs;
use super::traces::ChunkRow;
use crate::schema::{sessions, trace_chunks};
use crate::hub::{ChunkBlobStore, DeletionReport, HubStoreError, TraceDeletion};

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
                return Self::load_chunks(conn, Some(machine_id), false);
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
            blobs.delete(&c.blob_key)?;
            conn.immediate_transaction(|conn| {
                delete_chunk_docs(conn, c)?;
                diesel::delete(trace_chunks::table.find((
                    &c.machine_id,
                    &c.tool,
                    &c.source_hash,
                    c.seq,
                )))
                .execute(conn)?;
                Ok::<_, HubStoreError>(())
            })?;
            report.chunks_deleted += 1;
            sessions_deleted.insert((c.machine_id.clone(), c.tool.clone(), c.session_id.clone()));
        }
        report.sessions_deleted = u64::try_from(sessions_deleted.len()).unwrap_or(u64::MAX);
        Ok(report)
    }
}
