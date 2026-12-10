use std::fs;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::Path;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use rusqlite::{Connection, OpenFlags, params};
use thiserror::Error;
use tokonomi_core::model::{ParseWarning, Tool};
use tokonomi_core::redact::redact_with_policy;
use tokonomi_core::trace::{
    encode_chunk, export_antigravity_rows, should_flush_tail, split_jsonl_chunks, throttle_delay_us,
};
use tokonomi_store::error::StoreError;
use tokonomi_store::store::{LocalStore, TraceCursor, effective_trace_cursor};

use crate::auth::{AgentAuthError, HubClient};

#[derive(Debug, Error)]
pub enum TraceShipError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Store(#[from] StoreError),
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ShipOutcome {
    pub chunks_uploaded: u64,
    pub stopped: bool,
    pub warnings: Vec<ParseWarning>,
}

fn file_identity(meta: &fs::Metadata) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        Some(format!("{}:{}", meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

pub fn session_id_for(tool: Tool, path: &Path) -> String {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    // Codex names rollouts `rollout-<timestamp>-<session uuid>.jsonl`.
    match (tool, stem.char_indices().rev().nth(35)) {
        (Tool::Codex, Some((start, _))) => stem[start..].to_owned(),
        _ => stem,
    }
}

fn table_has_column(conn: &Connection, table: &str, column: &str) -> Result<bool, rusqlite::Error> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let names = stmt.query_map([], |row| row.get::<_, String>(1))?;
    for name in names {
        if name? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn rows_after(
    conn: &Connection,
    table: &str,
    column: &str,
    after: Option<i64>,
) -> Result<Vec<(i64, Vec<u8>)>, rusqlite::Error> {
    if !table_has_column(conn, table, column)? {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare(&format!(
        "SELECT idx, {column} FROM {table} WHERE idx > ?1 ORDER BY idx"
    ))?;
    let rows = stmt.query_map(params![after.unwrap_or(i64::MIN)], |r| {
        Ok((r.get(0)?, r.get(1)?))
    })?;
    rows.collect()
}

#[derive(Debug)]
pub struct TraceShipper {
    started: Instant,
    backfill_bytes: u64,
}

impl TraceShipper {
    pub fn new(started: Instant) -> Self {
        Self {
            started,
            backfill_bytes: 0,
        }
    }

    fn allowed(client: &HubClient, tool: Tool) -> bool {
        client
            .policy()
            .is_some_and(|p| p.traces && p.allows_tool(tool))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "explicit store, client, clock and sleeper keep the shipper deterministic in tests"
    )]
    pub fn ship_jsonl_file(
        &mut self,
        store: &mut LocalStore,
        client: &mut HubClient,
        tool: Tool,
        path: &Path,
        backfill: bool,
        now_wall: Timestamp,
        sleep: &mut dyn FnMut(Duration),
    ) -> Result<ShipOutcome, TraceShipError> {
        if !Self::allowed(client, tool) {
            return Ok(ShipOutcome::default());
        }
        let source_path = path.to_string_lossy().into_owned();
        let meta = fs::metadata(path)?;
        let saved = store.get_trace_cursor(&source_path)?;
        let mut cursor = effective_trace_cursor(
            tool,
            &source_path,
            saved.as_ref(),
            file_identity(&meta).as_deref(),
            meta.len(),
            now_wall.as_microsecond(),
        );
        let mut file = fs::File::open(path)?;
        file.seek(SeekFrom::Start(cursor.byte_offset))?;
        let mut pending = Vec::new();
        file.read_to_end(&mut pending)?;
        let modified_us = meta
            .modified()
            .ok()
            .and_then(|t| Timestamp::try_from(t).ok())
            .map_or(i64::MIN, Timestamp::as_microsecond);
        let flush_tail = should_flush_tail(modified_us, now_wall.as_microsecond());
        let split = split_jsonl_chunks(&pending, flush_tail);

        let mut outcome = ShipOutcome::default();
        let session = session_id_for(tool, path);
        if self.upload(
            store,
            client,
            tool,
            &session,
            saved.as_ref(),
            &mut cursor,
            &split.chunks,
            backfill,
            sleep,
            &mut outcome,
        )? {
            cursor.byte_offset += split.consumed;
            store.put_trace_cursor(&cursor)?;
        }
        Ok(outcome)
    }

    pub fn ship_antigravity_db(
        &mut self,
        store: &mut LocalStore,
        client: &mut HubClient,
        db_path: &Path,
        backfill: bool,
        now_wall: Timestamp,
        sleep: &mut dyn FnMut(Duration),
    ) -> Result<ShipOutcome, TraceShipError> {
        if !Self::allowed(client, Tool::Antigravity) {
            return Ok(ShipOutcome::default());
        }
        let source_path = db_path.to_string_lossy().into_owned();
        let meta = fs::metadata(db_path)?;
        let saved = store.get_trace_cursor(&source_path)?;
        let mut cursor = effective_trace_cursor(
            Tool::Antigravity,
            &source_path,
            saved.as_ref(),
            file_identity(&meta).as_deref(),
            meta.len(),
            now_wall.as_microsecond(),
        );
        let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.busy_timeout(Duration::from_millis(5_000))?;
        let step_column = if table_has_column(&conn, "steps", "data")? {
            "data"
        } else {
            "metadata"
        };
        let steps = rows_after(&conn, "steps", step_column, cursor.last_row_idx)?;
        let meta_rows = rows_after(&conn, "gen_metadata", "data", cursor.last_meta_idx)?;
        let export = export_antigravity_rows(
            &steps,
            &meta_rows,
            cursor.last_row_idx,
            cursor.last_meta_idx,
        );
        let split = split_jsonl_chunks(&export.bytes, true);

        let mut outcome = ShipOutcome {
            warnings: export.warnings,
            ..ShipOutcome::default()
        };
        let session = session_id_for(Tool::Antigravity, db_path);
        if self.upload(
            store,
            client,
            Tool::Antigravity,
            &session,
            saved.as_ref(),
            &mut cursor,
            &split.chunks,
            backfill,
            sleep,
            &mut outcome,
        )? {
            cursor.last_row_idx = export.last_row_idx;
            cursor.last_meta_idx = export.last_meta_idx;
            store.put_trace_cursor(&cursor)?;
        }
        Ok(outcome)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "shared upload loop for JSONL and Antigravity sources"
    )]
    fn upload(
        &mut self,
        store: &mut LocalStore,
        client: &mut HubClient,
        tool: Tool,
        session_id: &str,
        saved: Option<&TraceCursor>,
        cursor: &mut TraceCursor,
        chunks: &[Vec<u8>],
        backfill: bool,
        sleep: &mut dyn FnMut(Duration),
        outcome: &mut ShipOutcome,
    ) -> Result<bool, TraceShipError> {
        if chunks.is_empty() {
            return Ok(false);
        }
        // Persist the source hash before uploading so a retry reuses it and the Hub deduplicates.
        if saved != Some(&*cursor) {
            store.put_trace_cursor(cursor)?;
        }
        let redaction = client
            .policy()
            .map(|p| p.redaction.clone())
            .unwrap_or_default();
        for raw in chunks {
            let redacted = match std::str::from_utf8(raw) {
                Ok(text) => redact_with_policy(text, &redaction).into_bytes(),
                Err(_) => raw.clone(),
            };
            let encoded = encode_chunk(&redacted)?;
            if backfill {
                self.backfill_bytes += u64::try_from(encoded.compressed.len()).unwrap_or(u64::MAX);
                let elapsed = u64::try_from(self.started.elapsed().as_micros()).unwrap_or(u64::MAX);
                let wait = throttle_delay_us(self.backfill_bytes, elapsed, true);
                if wait > 0 {
                    sleep(Duration::from_micros(wait));
                }
            }
            let headers = [
                ("X-Tokonomi-Tool", tool.as_str().to_owned()),
                ("X-Tokonomi-Session-Id", session_id.to_owned()),
                ("X-Tokonomi-Source-Hash", cursor.source_hash.clone()),
                ("X-Tokonomi-Seq", cursor.next_seq.to_string()),
                ("X-Tokonomi-Sha256", encoded.sha256.clone()),
            ];
            match client.post_trace_chunk(&headers, &encoded.compressed) {
                Ok(resp) if resp.status == 200 => {
                    cursor.next_seq += 1;
                    outcome.chunks_uploaded += 1;
                }
                Err(AgentAuthError::ReEnrollRequired) => {
                    outcome.stopped = true;
                    return Ok(false);
                }
                Ok(_) | Err(_) => return Ok(false),
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{AgentEndpoint, Credentials, HubResponse, HubTransport};
    use tempfile::TempDir;

    struct AcceptAll;

    impl HubTransport for AcceptAll {
        fn post(&self, _u: &str, _b: Option<&str>, _j: &str) -> Result<HubResponse, String> {
            Ok(HubResponse {
                status: 200,
                body: r#"{"collection_policy":{"traces":true,"tools":["claude_code","codex","antigravity"],"exclude_projects":[],"exclude_trace_projects":[],"redaction":{"enabled":true,"extra_patterns":[]}}}"#.to_owned(),
            })
        }

        fn post_bytes(
            &self,
            url: &str,
            bearer: Option<&str>,
            _h: &[(&str, String)],
            _b: &[u8],
        ) -> Result<HubResponse, String> {
            self.post(url, bearer, "")
        }
    }

    fn client() -> Result<HubClient, Box<dyn std::error::Error>> {
        let creds = Credentials {
            hub_url: "https://hub.example.com".to_owned(),
            machine_id: "m".to_owned(),
            machine_secret: "tks_1".to_owned(),
        };
        let mut client = HubClient::new(creds, Box::new(AcceptAll), false)?;
        client.post(AgentEndpoint::Heartbeat, "{}")?;
        Ok(client)
    }

    #[test]
    fn file_identity_distinguishes_files() -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        fs::write(&a, "x")?;
        fs::write(&b, "x")?;
        let id_a = file_identity(&fs::metadata(&a)?);
        assert_eq!(id_a, file_identity(&fs::metadata(&a)?));
        assert_ne!(id_a, file_identity(&fs::metadata(&b)?));
        assert!(id_a.is_some_and(|id| id.contains(':')));
        Ok(())
    }

    #[test]
    fn antigravity_metadata_column_and_malformed_rows_are_exported_with_warnings()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let db = dir.path().join("c.db");
        let conn = Connection::open(&db)?;
        conn.execute_batch(
            "CREATE TABLE steps (idx INTEGER PRIMARY KEY, metadata BLOB);
             INSERT INTO steps VALUES (1, x'0801'), (2, x'0f');",
        )?;
        drop(conn);
        let mut store = LocalStore::open_in_memory()?;
        let mut hub = client()?;
        let out = TraceShipper::new(Instant::now()).ship_antigravity_db(
            &mut store,
            &mut hub,
            &db,
            false,
            Timestamp::now(),
            &mut |_| {},
        )?;
        assert_eq!(out.chunks_uploaded, 1);
        assert_eq!(out.warnings.len(), 1);
        let cursor = store
            .get_trace_cursor(&db.to_string_lossy())?
            .ok_or("cursor")?;
        assert_eq!((cursor.last_row_idx, cursor.last_meta_idx), (Some(2), None));
        Ok(())
    }

    #[test]
    fn backfill_without_pending_delay_does_not_sleep() -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let path = dir.path().join("s.jsonl");
        fs::write(&path, "{\"a\":1}\n")?;
        let started = Instant::now()
            .checked_sub(Duration::from_secs(60))
            .unwrap_or_else(Instant::now);
        let mut sleeps = Vec::new();
        let out = TraceShipper::new(started).ship_jsonl_file(
            &mut LocalStore::open_in_memory()?,
            &mut client()?,
            Tool::ClaudeCode,
            &path,
            true,
            Timestamp::now() + jiff::SignedDuration::from_hours(1),
            &mut |d| sleeps.push(d),
        )?;
        assert_eq!(out.chunks_uploaded, 1);
        assert!(sleeps.is_empty(), "{sleeps:?}");
        Ok(())
    }
}
