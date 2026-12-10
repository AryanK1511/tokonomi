use std::collections::BTreeSet;
use std::fmt;
use std::path::Path;
use std::str::FromStr;
use std::sync::{Mutex, MutexGuard};

use diesel::connection::SimpleConnection;
use diesel::migration::{Migration, MigrationSource};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use diesel::sqlite::{Sqlite, SqliteConnection};
use diesel_migrations::{EmbeddedMigrations, MigrationHarness, embed_migrations};
use jiff::Timestamp;
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent, merge_events, sha256_hex};
use tokonomi_core::trace::{
    TOOL_OUTPUT_INDEX_BYTES, TraceDocKind, blob_key, decode_chunk, extract_trace_docs,
};

use crate::schema::{hub_usage_events, machines, sessions, trace_chunks};
use crate::{
    ChunkBlobStore, ChunkUpload, DeletionReport, HubStoreError, IndexReport, IngestOutcome,
    NewMachine, PutChunkOutcome, SEARCH_LIMIT_CAP, SearchFilter, SessionRollup, TraceChunkRecord,
    TraceDeletion, TraceHit,
};

const BUSY_TIMEOUT_MS: u64 = 5_000;
const MIGRATIONS: EmbeddedMigrations = embed_migrations!("migrations");

#[derive(Queryable, Selectable, Insertable, AsChangeset)]
#[diesel(table_name = hub_usage_events, primary_key(machine_id, event_id), treat_none_as_null = true)]
#[diesel(check_for_backend(Sqlite))]
struct HubEventRow {
    machine_id: String,
    event_id: String,
    tool: String,
    model: String,
    session_id: String,
    is_subagent: bool,
    subagent_id: Option<String>,
    project: Option<String>,
    parent_session_id: Option<String>,
    timestamp_us: i64,
    day_utc: String,
    input_tokens: i64,
    output_tokens: i64,
    thinking_tokens: i64,
    cache_read_tokens: i64,
    cache_write_5m_tokens: i64,
    cache_write_1h_tokens: i64,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = sessions)]
#[diesel(check_for_backend(Sqlite))]
struct SessionRow {
    machine_id: String,
    tool: String,
    session_id: String,
    project: Option<String>,
    parent_session_id: Option<String>,
    is_subagent: bool,
    first_event_us: i64,
    last_event_us: i64,
    event_count: i64,
    input_tokens: i64,
    output_tokens: i64,
    thinking_tokens: i64,
    cache_read_tokens: i64,
    cache_write_5m_tokens: i64,
    cache_write_1h_tokens: i64,
}

#[derive(Clone, Queryable, Selectable, Insertable)]
#[diesel(table_name = trace_chunks)]
#[diesel(check_for_backend(Sqlite))]
struct ChunkRow {
    machine_id: String,
    tool: String,
    session_id: String,
    source_hash: String,
    seq: i64,
    sha256: String,
    blob_key: String,
    compressed_bytes: i64,
    parser_version: i64,
    indexed_at_us: Option<i64>,
}

#[derive(QueryableByName)]
struct TextRow {
    #[diesel(sql_type = Text)]
    value: String,
}

#[derive(QueryableByName)]
struct IntRow {
    #[diesel(sql_type = BigInt)]
    value: i64,
}

#[derive(QueryableByName)]
struct HitRow {
    #[diesel(sql_type = Text)]
    machine_id: String,
    #[diesel(sql_type = Text)]
    tool: String,
    #[diesel(sql_type = Text)]
    session_id: String,
    #[diesel(sql_type = Text)]
    source_hash: String,
    #[diesel(sql_type = BigInt)]
    seq: i64,
    #[diesel(sql_type = Text)]
    kind: String,
    #[diesel(sql_type = Nullable<BigInt>)]
    timestamp_us: Option<i64>,
    #[diesel(sql_type = Text)]
    snippet: String,
}

pub struct HubStore {
    conn: Mutex<SqliteConnection>,
}

impl fmt::Debug for HubStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HubStore").finish_non_exhaustive()
    }
}

fn to_i64(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

fn to_u64(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

fn parse_tool(s: &str) -> Result<Tool, HubStoreError> {
    Tool::from_str(s).map_err(|e| HubStoreError::Database(e.to_string()))
}

fn event_to_row(machine_id: &str, e: &UsageEvent) -> HubEventRow {
    HubEventRow {
        machine_id: machine_id.to_owned(),
        event_id: e.event_id.clone(),
        tool: e.tool.as_str().to_owned(),
        model: e.model.clone(),
        session_id: e.session_id.clone(),
        is_subagent: e.is_subagent,
        subagent_id: e.subagent_id.clone(),
        project: e.project.clone(),
        parent_session_id: e.parent_session_id.clone(),
        timestamp_us: e.timestamp.as_microsecond(),
        day_utc: e.timestamp.strftime("%Y-%m-%d").to_string(),
        input_tokens: to_i64(e.tokens.input_tokens),
        output_tokens: to_i64(e.tokens.output_tokens),
        thinking_tokens: to_i64(e.tokens.thinking_tokens),
        cache_read_tokens: to_i64(e.tokens.cache_read_tokens),
        cache_write_5m_tokens: to_i64(e.tokens.cache_write_5m_tokens),
        cache_write_1h_tokens: to_i64(e.tokens.cache_write_1h_tokens),
    }
}

fn row_to_event(r: HubEventRow) -> Result<UsageEvent, HubStoreError> {
    Ok(UsageEvent {
        tool: parse_tool(&r.tool)?,
        event_id: r.event_id,
        model: r.model,
        session_id: r.session_id,
        is_subagent: r.is_subagent,
        subagent_id: r.subagent_id,
        timestamp: Timestamp::from_microsecond(r.timestamp_us).unwrap_or(Timestamp::UNIX_EPOCH),
        tokens: TokenCounts {
            input_tokens: to_u64(r.input_tokens),
            output_tokens: to_u64(r.output_tokens),
            thinking_tokens: to_u64(r.thinking_tokens),
            cache_read_tokens: to_u64(r.cache_read_tokens),
            cache_write_5m_tokens: to_u64(r.cache_write_5m_tokens),
            cache_write_1h_tokens: to_u64(r.cache_write_1h_tokens),
        },
        project: r.project,
        parent_session_id: r.parent_session_id,
    })
}

fn chunk_to_record(r: ChunkRow) -> Result<TraceChunkRecord, HubStoreError> {
    Ok(TraceChunkRecord {
        tool: parse_tool(&r.tool)?,
        machine_id: r.machine_id,
        session_id: r.session_id,
        source_hash: r.source_hash,
        seq: to_u64(r.seq),
        sha256: r.sha256,
        blob_key: r.blob_key,
        compressed_bytes: to_u64(r.compressed_bytes),
        parser_version: r.parser_version,
        indexed_at_us: r.indexed_at_us,
    })
}

fn migration_error(err: impl fmt::Display) -> HubStoreError {
    HubStoreError::Migration(err.to_string())
}

fn migrate(conn: &mut SqliteConnection) -> Result<(), HubStoreError> {
    conn.immediate_transaction(|conn| {
        let known: Vec<String> = MigrationSource::<Sqlite>::migrations(&MIGRATIONS)
            .map_err(migration_error)?
            .iter()
            .map(|m| m.name().version().to_string())
            .collect();
        let applied = conn.applied_migrations().map_err(migration_error)?;
        if let Some(unknown) = applied.iter().find(|v| !known.contains(&v.to_string())) {
            return Err(HubStoreError::NewerSchema(unknown.to_string()));
        }
        conn.run_pending_migrations(MIGRATIONS)
            .map_err(migration_error)?;
        Ok(())
    })
}

const REFRESH_SESSION_SQL: &str = "
INSERT INTO sessions (machine_id, tool, session_id, project, parent_session_id, is_subagent,
    first_event_us, last_event_us, event_count, input_tokens, output_tokens, thinking_tokens,
    cache_read_tokens, cache_write_5m_tokens, cache_write_1h_tokens)
SELECT e.machine_id, e.tool, e.session_id,
    (SELECT p.project FROM hub_usage_events p
      WHERE p.machine_id = e.machine_id AND p.tool = e.tool AND p.session_id = e.session_id
        AND p.project <> '' ORDER BY p.timestamp_us, p.event_id LIMIT 1),
    (SELECT p.parent_session_id FROM hub_usage_events p
      WHERE p.machine_id = e.machine_id AND p.tool = e.tool AND p.session_id = e.session_id
        AND p.parent_session_id <> '' ORDER BY p.timestamp_us, p.event_id LIMIT 1),
    MAX(e.is_subagent), MIN(e.timestamp_us), MAX(e.timestamp_us), COUNT(*),
    SUM(e.input_tokens), SUM(e.output_tokens), SUM(e.thinking_tokens),
    SUM(e.cache_read_tokens), SUM(e.cache_write_5m_tokens), SUM(e.cache_write_1h_tokens)
FROM hub_usage_events e
WHERE e.machine_id = ?1 AND e.tool = ?2 AND e.session_id = ?3
GROUP BY e.machine_id, e.tool, e.session_id
ON CONFLICT (machine_id, tool, session_id) DO UPDATE SET
    project = excluded.project,
    parent_session_id = excluded.parent_session_id,
    is_subagent = excluded.is_subagent,
    first_event_us = excluded.first_event_us,
    last_event_us = excluded.last_event_us,
    event_count = excluded.event_count,
    input_tokens = excluded.input_tokens,
    output_tokens = excluded.output_tokens,
    thinking_tokens = excluded.thinking_tokens,
    cache_read_tokens = excluded.cache_read_tokens,
    cache_write_5m_tokens = excluded.cache_write_5m_tokens,
    cache_write_1h_tokens = excluded.cache_write_1h_tokens";

const SEARCH_SQL: &str = "
SELECT trace_fts.machine_id AS machine_id, trace_fts.tool AS tool, trace_fts.session_id AS session_id,
    trace_fts.source_hash AS source_hash, trace_fts.seq AS seq, trace_fts.kind AS kind, trace_fts.timestamp_us AS timestamp_us,
    snippet(trace_fts, 0, '', '', '...', 32) AS snippet
FROM trace_fts
LEFT JOIN sessions s
    ON s.machine_id = trace_fts.machine_id AND s.tool = trace_fts.tool AND s.session_id = trace_fts.session_id
WHERE trace_fts MATCH ?1
    AND (?2 IS NULL OR trace_fts.machine_id = ?2)
    AND (?3 IS NULL OR trace_fts.tool = ?3)
    AND (?4 IS NULL OR s.project = ?4)
    AND (?5 IS NULL OR trace_fts.session_id = ?5)
    AND (?6 IS NULL OR trace_fts.timestamp_us >= ?6)
    AND (?7 IS NULL OR trace_fts.timestamp_us <= ?7)
ORDER BY bm25(trace_fts), trace_fts.machine_id, trace_fts.tool, trace_fts.source_hash, trace_fts.seq, trace_fts.doc_ordinal
LIMIT ?8";

fn fts_query(query: &str) -> Option<String> {
    let terms: Vec<String> = query
        .split_whitespace()
        .filter(|t| t.chars().any(char::is_alphanumeric))
        .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

fn kind_str(kind: TraceDocKind) -> Result<String, HubStoreError> {
    match serde_json::to_value(kind) {
        Ok(serde_json::Value::String(s)) => Ok(s),
        other => Err(HubStoreError::Database(format!(
            "unexpected kind encoding {other:?}"
        ))),
    }
}

fn truncate_utf8(s: &str, max: usize) -> &str {
    let end = (0..=max.min(s.len()))
        .rev()
        .find(|&i| s.is_char_boundary(i))
        .unwrap_or(0);
    &s[..end]
}

fn delete_chunk_docs(conn: &mut SqliteConnection, c: &ChunkRow) -> Result<(), HubStoreError> {
    diesel::sql_query(
        "DELETE FROM trace_fts WHERE machine_id = ?1 AND tool = ?2 AND source_hash = ?3 AND seq = ?4",
    )
    .bind::<Text, _>(&c.machine_id)
    .bind::<Text, _>(&c.tool)
    .bind::<Text, _>(&c.source_hash)
    .bind::<BigInt, _>(c.seq)
    .execute(conn)?;
    Ok(())
}

fn load_chunk_text(blobs: &dyn ChunkBlobStore, c: &ChunkRow) -> Result<Vec<u8>, String> {
    let bytes = blobs
        .get(&c.blob_key)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "blob missing from trace archive".to_owned())?;
    if sha256_hex(&bytes) != c.sha256 {
        return Err("blob fails its sha256 check".to_owned());
    }
    decode_chunk(&bytes).map_err(|e| format!("blob fails to decompress: {e}"))
}

fn index_chunk(
    conn: &mut SqliteConnection,
    blobs: &dyn ChunkBlobStore,
    c: &ChunkRow,
    now_us: i64,
) -> Result<Result<(), String>, HubStoreError> {
    let raw = match load_chunk_text(blobs, c) {
        Ok(raw) => raw,
        Err(reason) => {
            return Ok(Err(format!(
                "skipping trace chunk {}: {reason}",
                c.blob_key
            )));
        }
    };
    let docs = extract_trace_docs(parse_tool(&c.tool)?, &raw);
    conn.immediate_transaction(|conn| {
        delete_chunk_docs(conn, c)?;
        for (ordinal, doc) in docs.iter().enumerate() {
            let text = if doc.kind == TraceDocKind::ToolOutput {
                truncate_utf8(&doc.text, TOOL_OUTPUT_INDEX_BYTES)
            } else {
                &doc.text
            };
            diesel::sql_query(
                "INSERT INTO trace_fts (text, machine_id, tool, session_id, source_hash, seq,
                    doc_ordinal, kind, timestamp_us) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )
            .bind::<Text, _>(text)
            .bind::<Text, _>(&c.machine_id)
            .bind::<Text, _>(&c.tool)
            .bind::<Text, _>(&c.session_id)
            .bind::<Text, _>(&c.source_hash)
            .bind::<BigInt, _>(c.seq)
            .bind::<BigInt, _>(i64::try_from(ordinal).unwrap_or(i64::MAX))
            .bind::<Text, _>(kind_str(doc.kind)?)
            .bind::<Nullable<BigInt>, _>(doc.timestamp_us)
            .execute(conn)?;
        }
        diesel::update(trace_chunks::table.find((&c.machine_id, &c.tool, &c.source_hash, c.seq)))
            .set(trace_chunks::indexed_at_us.eq(now_us))
            .execute(conn)?;
        Ok::<_, HubStoreError>(())
    })?;
    Ok(Ok(()))
}

impl HubStore {
    pub fn open(path: &Path) -> Result<Self, HubStoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let url = path.to_str().ok_or_else(|| {
            HubStoreError::Database(format!("path is not valid UTF-8: {}", path.display()))
        })?;
        let mut conn = SqliteConnection::establish(url)?;
        conn.batch_execute(&format!(
            "PRAGMA busy_timeout = {BUSY_TIMEOUT_MS}; PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;"
        ))?;
        migrate(&mut conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn connection(&self) -> Result<MutexGuard<'_, SqliteConnection>, HubStoreError> {
        self.conn()
    }

    fn conn(&self) -> Result<MutexGuard<'_, SqliteConnection>, HubStoreError> {
        self.conn
            .lock()
            .map_err(|_| HubStoreError::Database("hub store connection lock poisoned".to_owned()))
    }

    fn pragma_text(&self, sql: &str) -> Result<String, HubStoreError> {
        let row: TextRow = diesel::sql_query(sql).get_result(&mut *self.conn()?)?;
        Ok(row.value)
    }

    fn pragma_int(&self, sql: &str) -> Result<i64, HubStoreError> {
        let row: IntRow = diesel::sql_query(sql).get_result(&mut *self.conn()?)?;
        Ok(row.value)
    }

    pub fn journal_mode(&self) -> Result<String, HubStoreError> {
        self.pragma_text("SELECT journal_mode AS value FROM pragma_journal_mode()")
    }

    pub fn busy_timeout_ms(&self) -> Result<i64, HubStoreError> {
        self.pragma_int("SELECT timeout AS value FROM pragma_busy_timeout()")
    }

    pub fn synchronous_mode(&self) -> Result<i64, HubStoreError> {
        self.pragma_int("SELECT synchronous AS value FROM pragma_synchronous()")
    }

    pub fn table_names(&self) -> Result<Vec<String>, HubStoreError> {
        let rows: Vec<TextRow> = diesel::sql_query(
            "SELECT name AS value FROM sqlite_master WHERE type = 'table' ORDER BY name",
        )
        .load(&mut *self.conn()?)?;
        Ok(rows.into_iter().map(|r| r.value).collect())
    }

    pub fn create_machine(&self, machine: &NewMachine) -> Result<(), HubStoreError> {
        diesel::insert_into(machines::table)
            .values((
                machines::machine_id.eq(&machine.machine_id),
                machines::hostname.eq(&machine.hostname),
                machines::secret_hash.eq(&machine.secret_hash),
                machines::created_at_us.eq(machine.created_at_us),
            ))
            .execute(&mut *self.conn()?)?;
        Ok(())
    }

    pub fn ingest_events(
        &self,
        machine_id: &str,
        events: &[UsageEvent],
    ) -> Result<IngestOutcome, HubStoreError> {
        use hub_usage_events::dsl as hue;

        self.conn()?.immediate_transaction(|conn| {
            let mut outcome = IngestOutcome::default();
            let mut touched = BTreeSet::new();
            for event in events {
                let existing = hue::hub_usage_events
                    .find((machine_id, &event.event_id))
                    .select(HubEventRow::as_select())
                    .first(conn)
                    .optional()?;
                let merged = match existing {
                    Some(row) => {
                        touched.insert((row.tool.clone(), row.session_id.clone()));
                        merge_events(&row_to_event(row)?, event)
                    }
                    None => {
                        outcome.inserted += 1;
                        event.clone()
                    }
                };
                touched.insert((merged.tool.as_str().to_owned(), merged.session_id.clone()));
                let row = event_to_row(machine_id, &merged);
                diesel::insert_into(hue::hub_usage_events)
                    .values(&row)
                    .on_conflict((hue::machine_id, hue::event_id))
                    .do_update()
                    .set(&row)
                    .execute(conn)?;
            }
            for (tool, session_id) in &touched {
                diesel::sql_query(REFRESH_SESSION_SQL)
                    .bind::<Text, _>(machine_id)
                    .bind::<Text, _>(tool)
                    .bind::<Text, _>(session_id)
                    .execute(conn)?;
            }
            Ok(outcome)
        })
    }

    pub fn list_usage_events(&self, machine_id: &str) -> Result<Vec<UsageEvent>, HubStoreError> {
        use hub_usage_events::dsl as hue;

        hue::hub_usage_events
            .filter(hue::machine_id.eq(machine_id))
            .order((hue::timestamp_us.asc(), hue::event_id.asc()))
            .select(HubEventRow::as_select())
            .load(&mut *self.conn()?)?
            .into_iter()
            .map(row_to_event)
            .collect()
    }

    pub fn list_sessions(
        &self,
        machine_id: Option<&str>,
    ) -> Result<Vec<SessionRollup>, HubStoreError> {
        let mut query = sessions::table
            .order((
                sessions::machine_id.asc(),
                sessions::tool.asc(),
                sessions::session_id.asc(),
            ))
            .select(SessionRow::as_select())
            .into_boxed();
        if let Some(m) = machine_id {
            query = query.filter(sessions::machine_id.eq(m.to_owned()));
        }
        query
            .load(&mut *self.conn()?)?
            .into_iter()
            .map(|r| {
                Ok(SessionRollup {
                    tool: parse_tool(&r.tool)?,
                    machine_id: r.machine_id,
                    session_id: r.session_id,
                    project: r.project,
                    parent_session_id: r.parent_session_id,
                    is_subagent: r.is_subagent,
                    first_event_us: r.first_event_us,
                    last_event_us: r.last_event_us,
                    event_count: to_u64(r.event_count),
                    tokens: TokenCounts {
                        input_tokens: to_u64(r.input_tokens),
                        output_tokens: to_u64(r.output_tokens),
                        thinking_tokens: to_u64(r.thinking_tokens),
                        cache_read_tokens: to_u64(r.cache_read_tokens),
                        cache_write_5m_tokens: to_u64(r.cache_write_5m_tokens),
                        cache_write_1h_tokens: to_u64(r.cache_write_1h_tokens),
                    },
                })
            })
            .collect()
    }

    pub fn put_trace_chunk(
        &self,
        blobs: &dyn ChunkBlobStore,
        upload: &ChunkUpload,
    ) -> Result<PutChunkOutcome, HubStoreError> {
        if sha256_hex(&upload.compressed) != upload.sha256 {
            return Ok(PutChunkOutcome::ChecksumMismatch);
        }
        let tool = upload.tool.as_str();
        let seq = to_i64(upload.seq);
        let mut conn = self.conn()?;
        let existing: Option<String> = trace_chunks::table
            .find((&upload.machine_id, tool, &upload.source_hash, seq))
            .select(trace_chunks::sha256)
            .first(&mut *conn)
            .optional()?;
        if let Some(sha) = existing {
            return Ok(if sha == upload.sha256 {
                PutChunkOutcome::AlreadyStored
            } else {
                PutChunkOutcome::Conflict
            });
        }
        let key = blob_key(
            &upload.machine_id,
            upload.tool,
            &upload.source_hash,
            upload.seq,
        );
        match blobs.put(&key, &upload.compressed) {
            Err(crate::BlobError::AlreadyExists(_)) => return Ok(PutChunkOutcome::Conflict),
            other => other?,
        }
        diesel::insert_into(trace_chunks::table)
            .values(&ChunkRow {
                machine_id: upload.machine_id.clone(),
                tool: tool.to_owned(),
                session_id: upload.session_id.clone(),
                source_hash: upload.source_hash.clone(),
                seq,
                sha256: upload.sha256.clone(),
                blob_key: key,
                compressed_bytes: i64::try_from(upload.compressed.len()).unwrap_or(i64::MAX),
                parser_version: upload.parser_version,
                indexed_at_us: None,
            })
            .execute(&mut *conn)?;
        Ok(PutChunkOutcome::Stored)
    }

    fn load_chunks(
        conn: &mut SqliteConnection,
        machine_id: Option<&str>,
        only_unindexed: bool,
    ) -> Result<Vec<ChunkRow>, HubStoreError> {
        use trace_chunks::dsl as tc;

        let mut query = tc::trace_chunks
            .order((
                tc::machine_id.asc(),
                tc::tool.asc(),
                tc::source_hash.asc(),
                tc::seq.asc(),
            ))
            .select(ChunkRow::as_select())
            .into_boxed();
        if let Some(m) = machine_id {
            query = query.filter(tc::machine_id.eq(m.to_owned()));
        }
        if only_unindexed {
            query = query.filter(tc::indexed_at_us.is_null());
        }
        Ok(query.load(conn)?)
    }

    pub fn list_trace_chunks(
        &self,
        machine_id: Option<&str>,
    ) -> Result<Vec<TraceChunkRecord>, HubStoreError> {
        Self::load_chunks(&mut *self.conn()?, machine_id, false)?
            .into_iter()
            .map(chunk_to_record)
            .collect()
    }

    fn index_chunks(
        conn: &mut SqliteConnection,
        blobs: &dyn ChunkBlobStore,
        chunks: &[ChunkRow],
        now_us: i64,
    ) -> Result<IndexReport, HubStoreError> {
        let mut report = IndexReport::default();
        for chunk in chunks {
            match index_chunk(conn, blobs, chunk, now_us)? {
                Ok(()) => report.indexed += 1,
                Err(warning) => {
                    report.skipped += 1;
                    report.warnings.push(warning);
                }
            }
        }
        Ok(report)
    }

    pub fn index_pending(
        &self,
        blobs: &dyn ChunkBlobStore,
        now_us: i64,
    ) -> Result<IndexReport, HubStoreError> {
        let mut conn = self.conn()?;
        let pending = Self::load_chunks(&mut conn, None, true)?;
        Self::index_chunks(&mut conn, blobs, &pending, now_us)
    }

    pub fn reindex(
        &self,
        blobs: &dyn ChunkBlobStore,
        now_us: i64,
    ) -> Result<IndexReport, HubStoreError> {
        let mut conn = self.conn()?;
        conn.immediate_transaction(|conn| {
            diesel::sql_query("DELETE FROM trace_fts").execute(conn)?;
            diesel::update(trace_chunks::table)
                .set(trace_chunks::indexed_at_us.eq(None::<i64>))
                .execute(conn)?;
            Ok::<_, HubStoreError>(())
        })?;
        let all = Self::load_chunks(&mut conn, None, false)?;
        Self::index_chunks(&mut conn, blobs, &all, now_us)
    }

    pub fn search_traces(
        &self,
        query: &str,
        filter: &SearchFilter,
        limit: usize,
    ) -> Result<Vec<TraceHit>, HubStoreError> {
        let Some(fts) = fts_query(query) else {
            return Ok(Vec::new());
        };
        let limit = i64::try_from(limit.min(SEARCH_LIMIT_CAP)).unwrap_or(0);
        let rows: Vec<HitRow> = diesel::sql_query(SEARCH_SQL)
            .bind::<Text, _>(fts)
            .bind::<Nullable<Text>, _>(filter.machine_id.as_deref())
            .bind::<Nullable<Text>, _>(filter.tool.map(|t| t.as_str()))
            .bind::<Nullable<Text>, _>(filter.project.as_deref())
            .bind::<Nullable<Text>, _>(filter.session_id.as_deref())
            .bind::<Nullable<BigInt>, _>(filter.since_us)
            .bind::<Nullable<BigInt>, _>(filter.until_us)
            .bind::<BigInt, _>(limit)
            .load(&mut *self.conn()?)?;
        rows.into_iter()
            .map(|r| {
                Ok(TraceHit {
                    tool: parse_tool(&r.tool)?,
                    kind: serde_json::from_value(serde_json::Value::String(r.kind))
                        .map_err(|e| HubStoreError::Database(e.to_string()))?,
                    machine_id: r.machine_id,
                    session_id: r.session_id,
                    source_hash: r.source_hash,
                    seq: to_u64(r.seq),
                    timestamp_us: r.timestamp_us,
                    snippet: r.snippet,
                })
            })
            .collect()
    }

    fn target_chunks(
        conn: &mut SqliteConnection,
        target: &TraceDeletion,
    ) -> Result<Vec<ChunkRow>, HubStoreError> {
        use sessions::dsl as se;
        use trace_chunks::dsl as tc;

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
            TraceDeletion::Project { project } => se::sessions
                .filter(se::project.eq(project))
                .select((se::machine_id, se::tool, se::session_id))
                .load(conn)?,
        };
        let mut targets: BTreeSet<(String, String, String)> = roots.iter().cloned().collect();
        for (machine_id, tool, session_id) in &roots {
            let children: Vec<String> = se::sessions
                .filter(se::machine_id.eq(machine_id))
                .filter(se::tool.eq(tool))
                .filter(se::parent_session_id.eq(session_id))
                .select(se::session_id)
                .load(conn)?;
            targets.extend(
                children
                    .into_iter()
                    .map(|c| (machine_id.clone(), tool.clone(), c)),
            );
        }
        let mut chunks = Vec::new();
        for (machine_id, tool, session_id) in &targets {
            chunks.extend(
                tc::trace_chunks
                    .filter(tc::machine_id.eq(machine_id))
                    .filter(tc::tool.eq(tool))
                    .filter(tc::session_id.eq(session_id))
                    .select(ChunkRow::as_select())
                    .load(conn)?,
            );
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
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn debug_hides_connection() -> TestResult {
        let dir = tempfile::TempDir::new()?;
        let hub = HubStore::open(&dir.path().join("hub.sqlite"))?;
        assert_eq!(format!("{hub:?}"), "HubStore { .. }");
        Ok(())
    }

    #[test]
    fn reopening_creates_parent_dirs_and_keeps_known_migrations() -> TestResult {
        let dir = tempfile::TempDir::new()?;
        let db = dir.path().join("nested/hub/hub.sqlite");
        drop(HubStore::open(&db)?);
        let hub = HubStore::open(&db)?;
        hub.conn()?.batch_execute("PRAGMA synchronous = FULL;")?;
        assert_eq!(hub.synchronous_mode()?, 2);
        Ok(())
    }

    #[test]
    fn truncation_never_splits_a_utf8_character() {
        let text = format!("{}é tail", "a".repeat(TOOL_OUTPUT_INDEX_BYTES - 1));
        assert_eq!(
            truncate_utf8(&text, TOOL_OUTPUT_INDEX_BYTES).len(),
            TOOL_OUTPUT_INDEX_BYTES - 1
        );
        assert_eq!(truncate_utf8("short", TOOL_OUTPUT_INDEX_BYTES), "short");
    }
}
