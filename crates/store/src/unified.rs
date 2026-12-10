use std::collections::BTreeSet;
use std::fmt;
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use tokonomi_core::blob::ChunkBlobStore;
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent, merge_events};

use crate::error::StoreError;
use crate::store::{QueryFilter, SourceCursor, SubagentFilter, TraceCursor};

const BUSY_TIMEOUT: Duration = Duration::from_millis(5_000);
const MACHINE_ID_PREFIX: &str = "m_";
const MACHINE_ID_BYTES: usize = 16;
const DEFAULT_LOCAL_HOSTNAME: &str = "localhost";

pub const UNIFIED_SCHEMA_VERSION: &str = "20261211000000";
const KNOWN_SCHEMA_VERSIONS: [&str; 4] = [
    "20261209000000",
    "20261210000000",
    "20261210120000",
    UNIFIED_SCHEMA_VERSION,
];
const LEGACY_TABLES: [&str; 8] = [
    "machines",
    "join_tokens",
    "usage_events",
    "hub_usage_events",
    "sessions",
    "trace_chunks",
    "source_cursors",
    "trace_cursors",
];

const MIGRATIONS_TABLE_SQL: &str = "
CREATE TABLE IF NOT EXISTS __diesel_schema_migrations (
    version VARCHAR(50) PRIMARY KEY NOT NULL,
    run_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
);";

const UNIFIED_SCHEMA_SQL: &str = "
CREATE TABLE machines (
    machine_id TEXT PRIMARY KEY NOT NULL,
    hostname TEXT NOT NULL,
    secret_hash BLOB UNIQUE,
    is_local BOOLEAN NOT NULL DEFAULT 0,
    created_at_us BIGINT NOT NULL,
    revoked_at_us BIGINT,
    os TEXT,
    arch TEXT,
    agent_version TEXT,
    last_seen_at_us BIGINT
);
CREATE UNIQUE INDEX idx_machines_single_local ON machines (is_local) WHERE is_local = 1;

CREATE TABLE join_tokens (
    token_hash BLOB PRIMARY KEY NOT NULL,
    machine_id TEXT REFERENCES machines (machine_id),
    created_at_us BIGINT NOT NULL,
    expires_at_us BIGINT NOT NULL,
    consumed_at_us BIGINT
);

CREATE TABLE usage_events (
    machine_id TEXT NOT NULL REFERENCES machines (machine_id),
    event_id TEXT NOT NULL,
    tool TEXT NOT NULL,
    model TEXT NOT NULL,
    session_id TEXT NOT NULL,
    is_subagent BOOLEAN NOT NULL,
    subagent_id TEXT,
    project TEXT,
    parent_session_id TEXT,
    timestamp_us BIGINT NOT NULL,
    day_utc TEXT NOT NULL,
    input_tokens BIGINT NOT NULL,
    output_tokens BIGINT NOT NULL,
    thinking_tokens BIGINT NOT NULL,
    cache_read_tokens BIGINT NOT NULL,
    cache_write_5m_tokens BIGINT NOT NULL,
    cache_write_1h_tokens BIGINT NOT NULL,
    synced_at BIGINT,
    PRIMARY KEY (machine_id, event_id)
);
CREATE INDEX idx_usage_events_unsynced
    ON usage_events (machine_id, timestamp_us, event_id) WHERE synced_at IS NULL;
CREATE INDEX idx_usage_events_session ON usage_events (machine_id, tool, session_id);
CREATE INDEX idx_usage_events_time ON usage_events (timestamp_us, tool, model);

CREATE TABLE sessions (
    machine_id TEXT NOT NULL REFERENCES machines (machine_id),
    tool TEXT NOT NULL,
    session_id TEXT NOT NULL,
    project TEXT,
    parent_session_id TEXT,
    is_subagent BOOLEAN NOT NULL,
    first_event_us BIGINT NOT NULL,
    last_event_us BIGINT NOT NULL,
    event_count BIGINT NOT NULL,
    input_tokens BIGINT NOT NULL,
    output_tokens BIGINT NOT NULL,
    thinking_tokens BIGINT NOT NULL,
    cache_read_tokens BIGINT NOT NULL,
    cache_write_5m_tokens BIGINT NOT NULL,
    cache_write_1h_tokens BIGINT NOT NULL,
    PRIMARY KEY (machine_id, tool, session_id)
);
CREATE INDEX idx_sessions_project ON sessions (project);
CREATE INDEX idx_sessions_parent ON sessions (machine_id, tool, parent_session_id);

CREATE TABLE trace_chunks (
    machine_id TEXT NOT NULL REFERENCES machines (machine_id),
    tool TEXT NOT NULL,
    session_id TEXT NOT NULL,
    source_hash TEXT NOT NULL,
    seq BIGINT NOT NULL,
    sha256 TEXT NOT NULL,
    blob_key TEXT NOT NULL,
    compressed_bytes BIGINT NOT NULL,
    parser_version BIGINT NOT NULL,
    captured_at_us BIGINT NOT NULL
        DEFAULT (CAST((julianday('now') - 2440587.5) * 86400000000.0 AS INTEGER)),
    project TEXT,
    synced_at_us BIGINT,
    indexed_at_us BIGINT,
    PRIMARY KEY (machine_id, tool, source_hash, seq)
);
CREATE INDEX idx_trace_chunks_session ON trace_chunks (machine_id, tool, session_id);
CREATE INDEX idx_trace_chunks_unindexed ON trace_chunks (indexed_at_us)
    WHERE indexed_at_us IS NULL;
CREATE INDEX idx_trace_chunks_unsynced
    ON trace_chunks (machine_id, captured_at_us, source_hash, seq) WHERE synced_at_us IS NULL;

CREATE VIRTUAL TABLE IF NOT EXISTS trace_fts USING fts5(
    text,
    machine_id UNINDEXED,
    tool UNINDEXED,
    session_id UNINDEXED,
    source_hash UNINDEXED,
    seq UNINDEXED,
    doc_ordinal UNINDEXED,
    kind UNINDEXED,
    timestamp_us UNINDEXED,
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TABLE source_cursors (
    source_path TEXT PRIMARY KEY NOT NULL,
    file_id TEXT,
    byte_offset BIGINT NOT NULL,
    last_row_idx BIGINT,
    checkpoint_json TEXT
);

CREATE TABLE trace_cursors (
    source_path TEXT PRIMARY KEY NOT NULL,
    file_id TEXT,
    byte_offset BIGINT NOT NULL,
    last_row_idx BIGINT,
    last_meta_idx BIGINT,
    next_seq BIGINT NOT NULL,
    source_hash TEXT NOT NULL
);";

const REFRESH_SESSION_SQL: &str = "
INSERT INTO sessions (machine_id, tool, session_id, project, parent_session_id, is_subagent,
    first_event_us, last_event_us, event_count, input_tokens, output_tokens, thinking_tokens,
    cache_read_tokens, cache_write_5m_tokens, cache_write_1h_tokens)
SELECT e.machine_id, e.tool, e.session_id,
    (SELECT p.project FROM usage_events p
      WHERE p.machine_id = e.machine_id AND p.tool = e.tool AND p.session_id = e.session_id
        AND p.project <> '' ORDER BY p.timestamp_us, p.event_id LIMIT 1),
    (SELECT p.parent_session_id FROM usage_events p
      WHERE p.machine_id = e.machine_id AND p.tool = e.tool AND p.session_id = e.session_id
        AND p.parent_session_id <> '' ORDER BY p.timestamp_us, p.event_id LIMIT 1),
    MAX(e.is_subagent), MIN(e.timestamp_us), MAX(e.timestamp_us), COUNT(*),
    SUM(e.input_tokens), SUM(e.output_tokens), SUM(e.thinking_tokens),
    SUM(e.cache_read_tokens), SUM(e.cache_write_5m_tokens), SUM(e.cache_write_1h_tokens)
FROM usage_events e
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

const EVENT_COLUMNS: &str = "machine_id, event_id, tool, model, session_id, is_subagent, \
    subagent_id, project, parent_session_id, timestamp_us, input_tokens, output_tokens, \
    thinking_tokens, cache_read_tokens, cache_write_5m_tokens, cache_write_1h_tokens";

const SESSION_COLUMNS: &str = "machine_id, tool, session_id, project, parent_session_id, \
    is_subagent, first_event_us, last_event_us, event_count, input_tokens, output_tokens, \
    thinking_tokens, cache_read_tokens, cache_write_5m_tokens, cache_write_1h_tokens";

const CHUNK_COLUMNS: &str = "machine_id, tool, session_id, source_hash, seq, sha256, blob_key, \
    compressed_bytes, parser_version, captured_at_us, project, synced_at_us, indexed_at_us";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalMachineRecord {
    pub machine_id: String,
    pub hostname: String,
    pub is_local: bool,
    pub has_secret: bool,
    pub os: Option<String>,
    pub arch: Option<String>,
    pub agent_version: Option<String>,
    pub last_seen_at_us: Option<i64>,
    pub created_at_us: i64,
    pub revoked_at_us: Option<i64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnifiedSessionRollup {
    pub machine_id: String,
    pub tool: Tool,
    pub session_id: String,
    pub project: Option<String>,
    pub parent_session_id: Option<String>,
    pub is_subagent: bool,
    pub first_event_us: i64,
    pub last_event_us: i64,
    pub event_count: u64,
    pub tokens: TokenCounts,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewLocalTraceChunk {
    pub tool: Tool,
    pub session_id: String,
    pub source_hash: String,
    pub seq: u64,
    pub sha256: String,
    pub blob_key: String,
    pub compressed_bytes: u64,
    pub parser_version: i64,
    pub captured_at_us: i64,
    pub project: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalTraceChunkRecord {
    pub machine_id: String,
    pub tool: Tool,
    pub session_id: String,
    pub source_hash: String,
    pub seq: u64,
    pub sha256: String,
    pub blob_key: String,
    pub compressed_bytes: u64,
    pub parser_version: i64,
    pub captured_at_us: i64,
    pub project: Option<String>,
    pub synced_at_us: Option<i64>,
    pub indexed_at_us: Option<i64>,
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct PurgeReport {
    pub chunks_deleted: u64,
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct ResyncReport {
    pub events_reset: u64,
    pub chunks_reset: u64,
}

pub struct TokonomiStore {
    conn: Connection,
    local_machine_id: String,
}

impl fmt::Debug for TokonomiStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokonomiStore").finish_non_exhaustive()
    }
}

fn to_i64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn limit_param(limit: usize) -> i64 {
    i64::try_from(limit).unwrap_or(i64::MAX)
}

fn to_u64(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

fn now_us() -> i64 {
    Timestamp::now().as_microsecond()
}

fn parse_tool(raw: &str) -> rusqlite::Result<Tool> {
    Tool::from_str(raw).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            format!("unknown tool `{raw}`: {err}").into(),
        )
    })
}

fn tokens_at(row: &Row<'_>, first: usize) -> rusqlite::Result<TokenCounts> {
    Ok(TokenCounts {
        input_tokens: to_u64(row.get(first)?),
        output_tokens: to_u64(row.get(first + 1)?),
        thinking_tokens: to_u64(row.get(first + 2)?),
        cache_read_tokens: to_u64(row.get(first + 3)?),
        cache_write_5m_tokens: to_u64(row.get(first + 4)?),
        cache_write_1h_tokens: to_u64(row.get(first + 5)?),
    })
}

fn row_to_event(row: &Row<'_>) -> rusqlite::Result<(String, UsageEvent)> {
    let timestamp_us: i64 = row.get(9)?;
    Ok((
        row.get(0)?,
        UsageEvent {
            event_id: row.get(1)?,
            tool: parse_tool(&row.get::<_, String>(2)?)?,
            model: row.get(3)?,
            session_id: row.get(4)?,
            is_subagent: row.get(5)?,
            subagent_id: row.get(6)?,
            project: row.get(7)?,
            parent_session_id: row.get(8)?,
            timestamp: Timestamp::from_microsecond(timestamp_us).unwrap_or(Timestamp::UNIX_EPOCH),
            tokens: tokens_at(row, 10)?,
        },
    ))
}

fn row_to_session(row: &Row<'_>) -> rusqlite::Result<UnifiedSessionRollup> {
    Ok(UnifiedSessionRollup {
        machine_id: row.get(0)?,
        tool: parse_tool(&row.get::<_, String>(1)?)?,
        session_id: row.get(2)?,
        project: row.get(3)?,
        parent_session_id: row.get(4)?,
        is_subagent: row.get(5)?,
        first_event_us: row.get(6)?,
        last_event_us: row.get(7)?,
        event_count: to_u64(row.get(8)?),
        tokens: tokens_at(row, 9)?,
    })
}

fn row_to_chunk(row: &Row<'_>) -> rusqlite::Result<LocalTraceChunkRecord> {
    Ok(LocalTraceChunkRecord {
        machine_id: row.get(0)?,
        tool: parse_tool(&row.get::<_, String>(1)?)?,
        session_id: row.get(2)?,
        source_hash: row.get(3)?,
        seq: to_u64(row.get(4)?),
        sha256: row.get(5)?,
        blob_key: row.get(6)?,
        compressed_bytes: to_u64(row.get(7)?),
        parser_version: row.get(8)?,
        captured_at_us: row.get(9)?,
        project: row.get(10)?,
        synced_at_us: row.get(11)?,
        indexed_at_us: row.get(12)?,
    })
}

fn row_to_trace_cursor(row: &Row<'_>) -> rusqlite::Result<TraceCursor> {
    Ok(TraceCursor {
        source_path: row.get(0)?,
        file_id: row.get(1)?,
        byte_offset: to_u64(row.get(2)?),
        last_row_idx: row.get(3)?,
        last_meta_idx: row.get(4)?,
        next_seq: to_u64(row.get(5)?),
        source_hash: row.get(6)?,
    })
}

fn table_exists(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [name],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n > 0)
}

fn table_columns(conn: &Connection, table: &str) -> rusqlite::Result<BTreeSet<String>> {
    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info(?1)")?;
    let names = stmt.query_map([table], |r| r.get::<_, String>(0))?;
    names.collect()
}

fn column_or_null<'a>(columns: &BTreeSet<String>, name: &'a str) -> &'a str {
    if columns.contains(name) { name } else { "NULL" }
}

fn new_machine_id() -> Result<String, StoreError> {
    let mut buf = [0u8; MACHINE_ID_BYTES];
    getrandom::fill(&mut buf).map_err(|e| StoreError::Other(e.to_string()))?;
    let hex: String = buf.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("{MACHINE_ID_PREFIX}{hex}"))
}

fn ensure_local_machine(conn: &Connection) -> Result<String, StoreError> {
    let existing: Option<String> = conn
        .query_row(
            "SELECT machine_id FROM machines WHERE is_local = 1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = existing {
        return Ok(id);
    }
    let id = new_machine_id()?;
    conn.execute(
        "INSERT INTO machines (machine_id, hostname, secret_hash, is_local, created_at_us)
         VALUES (?1, ?2, NULL, 1, ?3)",
        params![id, DEFAULT_LOCAL_HOSTNAME, now_us()],
    )?;
    Ok(id)
}

fn refresh_session(
    conn: &Connection,
    machine_id: &str,
    tool: &str,
    session_id: &str,
) -> rusqlite::Result<()> {
    conn.execute(REFRESH_SESSION_SQL, params![machine_id, tool, session_id])?;
    Ok(())
}

fn copy_legacy_rows(tx: &Transaction<'_>, legacy: &BTreeSet<&str>) -> Result<(), StoreError> {
    if legacy.contains("machines") {
        let cols = table_columns(tx, "legacy_machines")?;
        tx.execute_batch(&format!(
            "INSERT INTO machines (machine_id, hostname, secret_hash, is_local, created_at_us,
                revoked_at_us, os, arch, agent_version, last_seen_at_us)
             SELECT machine_id, hostname, secret_hash, 0, created_at_us, revoked_at_us,
                {}, {}, {}, {} FROM legacy_machines;",
            column_or_null(&cols, "os"),
            column_or_null(&cols, "arch"),
            column_or_null(&cols, "agent_version"),
            column_or_null(&cols, "last_seen_at_us"),
        ))?;
    }
    let local_id = ensure_local_machine(tx)?;
    if legacy.contains("join_tokens") {
        tx.execute_batch(
            "INSERT INTO join_tokens (token_hash, machine_id, created_at_us, expires_at_us,
                consumed_at_us)
             SELECT token_hash, machine_id, created_at_us, expires_at_us, consumed_at_us
             FROM legacy_join_tokens;",
        )?;
    }
    if legacy.contains("hub_usage_events") {
        tx.execute_batch(&format!(
            "INSERT INTO usage_events ({EVENT_COLUMNS}, day_utc, synced_at)
             SELECT {EVENT_COLUMNS}, day_utc, NULL FROM legacy_hub_usage_events;"
        ))?;
    }
    if legacy.contains("usage_events") {
        let cols = table_columns(tx, "legacy_usage_events")?;
        tx.execute(
            &format!(
                "INSERT INTO usage_events ({EVENT_COLUMNS}, day_utc, synced_at)
                 SELECT ?1, event_id, tool, model, session_id, is_subagent, subagent_id, {}, {},
                    timestamp_us, input_tokens, output_tokens, thinking_tokens, cache_read_tokens,
                    cache_write_5m_tokens, cache_write_1h_tokens, day_utc, {}
                 FROM legacy_usage_events",
                column_or_null(&cols, "project"),
                column_or_null(&cols, "parent_session_id"),
                column_or_null(&cols, "synced_at"),
            ),
            [&local_id],
        )?;
    }
    if legacy.contains("sessions") {
        tx.execute_batch(&format!(
            "INSERT INTO sessions ({SESSION_COLUMNS})
             SELECT {SESSION_COLUMNS} FROM legacy_sessions;"
        ))?;
    }
    if legacy.contains("trace_chunks") {
        tx.execute_batch(
            "INSERT INTO trace_chunks (machine_id, tool, session_id, source_hash, seq, sha256,
                blob_key, compressed_bytes, parser_version, indexed_at_us)
             SELECT machine_id, tool, session_id, source_hash, seq, sha256, blob_key,
                compressed_bytes, parser_version, indexed_at_us
             FROM legacy_trace_chunks;",
        )?;
    }
    if legacy.contains("source_cursors") {
        tx.execute_batch(
            "INSERT INTO source_cursors (source_path, file_id, byte_offset, last_row_idx,
                checkpoint_json)
             SELECT source_path, file_id, byte_offset, last_row_idx, checkpoint_json
             FROM legacy_source_cursors;",
        )?;
    }
    if legacy.contains("trace_cursors") {
        tx.execute_batch(
            "INSERT INTO trace_cursors (source_path, file_id, byte_offset, last_row_idx,
                last_meta_idx, next_seq, source_hash)
             SELECT source_path, file_id, byte_offset, last_row_idx, last_meta_idx, next_seq,
                source_hash
             FROM legacy_trace_cursors;",
        )?;
    }
    let keys: Vec<(String, String)> = {
        let mut stmt = tx.prepare(
            "SELECT DISTINCT tool, session_id FROM usage_events e
             WHERE machine_id = ?1 AND NOT EXISTS (
                SELECT 1 FROM sessions s WHERE s.machine_id = e.machine_id
                    AND s.tool = e.tool AND s.session_id = e.session_id)",
        )?;
        let rows = stmt.query_map([&local_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for (tool, session_id) in keys {
        refresh_session(tx, &local_id, &tool, &session_id)?;
    }
    Ok(())
}

fn unify_schema(tx: &Transaction<'_>) -> Result<(), StoreError> {
    let mut legacy = BTreeSet::new();
    for table in LEGACY_TABLES {
        if table_exists(tx, table)? {
            tx.execute_batch(&format!("ALTER TABLE {table} RENAME TO legacy_{table};"))?;
            legacy.insert(table);
        }
    }
    let legacy_indexes: Vec<String> = {
        let mut stmt = tx.prepare(
            "SELECT name FROM sqlite_master
             WHERE type = 'index' AND sql IS NOT NULL AND tbl_name LIKE 'legacy\\_%' ESCAPE '\\'",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for index in legacy_indexes {
        tx.execute_batch(&format!("DROP INDEX \"{index}\";"))?;
    }
    tx.execute_batch(UNIFIED_SCHEMA_SQL)?;
    copy_legacy_rows(tx, &legacy)?;
    for table in &legacy {
        tx.execute_batch(&format!("DROP TABLE legacy_{table};"))?;
    }
    Ok(())
}

fn migrate(conn: &mut Connection) -> Result<String, StoreError> {
    conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
    let result = (|| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(MIGRATIONS_TABLE_SQL)?;
        let applied: Vec<String> = {
            let mut stmt = tx.prepare("SELECT version FROM __diesel_schema_migrations")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        if let Some(unknown) = applied
            .iter()
            .find(|v| !KNOWN_SCHEMA_VERSIONS.contains(&v.as_str()))
        {
            return Err(StoreError::NewerSchema(unknown.clone()));
        }
        if !applied.iter().any(|v| v == UNIFIED_SCHEMA_VERSION) {
            unify_schema(&tx)?;
            tx.execute(
                "INSERT INTO __diesel_schema_migrations (version) VALUES (?1)",
                [UNIFIED_SCHEMA_VERSION],
            )?;
        }
        let local_id = ensure_local_machine(&tx)?;
        tx.commit()?;
        Ok(local_id)
    })();
    conn.execute_batch("PRAGMA foreign_keys = ON;")?;
    result
}

/// Reads the Local Machine ID of an already-unified store without migrating or creating it.
pub fn peek_local_machine_id(path: &Path) -> Result<Option<String>, StoreError> {
    if !path.is_file() {
        return Ok(None);
    }
    let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    if !table_exists(&conn, "__diesel_schema_migrations")? {
        return Ok(None);
    }
    let unified: i64 = conn.query_row(
        "SELECT COUNT(*) FROM __diesel_schema_migrations WHERE version = ?1",
        [UNIFIED_SCHEMA_VERSION],
        |r| r.get(0),
    )?;
    if unified == 0 {
        return Ok(None);
    }
    Ok(conn
        .query_row(
            "SELECT machine_id FROM machines WHERE is_local = 1",
            [],
            |r| r.get(0),
        )
        .optional()?)
}

impl TokonomiStore {
    fn init(mut conn: Connection, enable_wal: bool) -> Result<Self, StoreError> {
        conn.busy_timeout(BUSY_TIMEOUT)?;
        if enable_wal {
            conn.pragma_update(None, "journal_mode", "WAL")?;
        }
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        let local_machine_id = migrate(&mut conn)?;
        Ok(Self {
            conn,
            local_machine_id,
        })
    }

    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        Self::init(Connection::open(path)?, true)
    }

    pub fn open_in_memory() -> Result<Self, StoreError> {
        Self::init(Connection::open_in_memory()?, false)
    }

    pub fn local_machine_id(&self) -> Result<String, StoreError> {
        Ok(self.local_machine_id.clone())
    }

    pub fn local_machine_record(&self) -> Result<LocalMachineRecord, StoreError> {
        Ok(self.conn.query_row(
            "SELECT machine_id, hostname, is_local, secret_hash IS NOT NULL, os, arch,
                agent_version, last_seen_at_us, created_at_us, revoked_at_us
             FROM machines WHERE machine_id = ?1",
            [&self.local_machine_id],
            |r| {
                Ok(LocalMachineRecord {
                    machine_id: r.get(0)?,
                    hostname: r.get(1)?,
                    is_local: r.get(2)?,
                    has_secret: r.get(3)?,
                    os: r.get(4)?,
                    arch: r.get(5)?,
                    agent_version: r.get(6)?,
                    last_seen_at_us: r.get(7)?,
                    created_at_us: r.get(8)?,
                    revoked_at_us: r.get(9)?,
                })
            },
        )?)
    }

    pub fn update_local_machine_seen(
        &mut self,
        hostname: &str,
        os: &str,
        arch: &str,
        agent_version: &str,
        now_us: i64,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE machines SET hostname = ?2, os = ?3, arch = ?4, agent_version = ?5,
                last_seen_at_us = ?6
             WHERE machine_id = ?1",
            params![
                self.local_machine_id,
                hostname,
                os,
                arch,
                agent_version,
                now_us
            ],
        )?;
        Ok(())
    }

    pub fn journal_mode(&self) -> Result<String, StoreError> {
        Ok(self
            .conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))?)
    }

    pub fn busy_timeout_ms(&self) -> Result<i64, StoreError> {
        Ok(self
            .conn
            .query_row("PRAGMA busy_timeout", [], |r| r.get(0))?)
    }

    pub fn synchronous_mode(&self) -> Result<i64, StoreError> {
        Ok(self
            .conn
            .query_row("PRAGMA synchronous", [], |r| r.get(0))?)
    }

    pub fn foreign_keys_enabled(&self) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))?)
    }

    pub fn data_version(&self) -> Result<i64, StoreError> {
        Ok(self
            .conn
            .query_row("PRAGMA data_version", [], |r| r.get(0))?)
    }

    pub fn table_names(&self) -> Result<Vec<String>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn create_remote_machine(
        &mut self,
        machine_id: &str,
        hostname: &str,
        secret_hash: &[u8],
        created_at_us: i64,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO machines (machine_id, hostname, secret_hash, is_local, created_at_us)
             VALUES (?1, ?2, ?3, 0, ?4)",
            params![machine_id, hostname, secret_hash, created_at_us],
        )?;
        Ok(())
    }

    fn upsert_events_in_tx(
        tx: &Transaction<'_>,
        machine_id: &str,
        events: &[UsageEvent],
    ) -> Result<u64, StoreError> {
        let mut inserted = 0u64;
        let mut touched = BTreeSet::new();
        for event in events {
            let existing = tx
                .query_row(
                    &format!(
                        "SELECT {EVENT_COLUMNS} FROM usage_events
                         WHERE machine_id = ?1 AND event_id = ?2"
                    ),
                    params![machine_id, event.event_id],
                    row_to_event,
                )
                .optional()?;
            let (merged, reset_sync) = match existing {
                Some((_, prev)) => {
                    touched.insert((prev.tool.as_str().to_owned(), prev.session_id.clone()));
                    let merged = merge_events(&prev, event);
                    let increased = merged.tokens != prev.tokens;
                    (merged, increased)
                }
                None => {
                    inserted += 1;
                    (event.clone(), true)
                }
            };
            touched.insert((merged.tool.as_str().to_owned(), merged.session_id.clone()));
            let t = &merged.tokens;
            tx.execute(
                &format!(
                    "INSERT INTO usage_events ({EVENT_COLUMNS}, day_utc, synced_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                        ?16, ?17, NULL)
                     ON CONFLICT (machine_id, event_id) DO UPDATE SET
                        tool = excluded.tool, model = excluded.model,
                        session_id = excluded.session_id, is_subagent = excluded.is_subagent,
                        subagent_id = excluded.subagent_id, project = excluded.project,
                        parent_session_id = excluded.parent_session_id,
                        timestamp_us = excluded.timestamp_us, day_utc = excluded.day_utc,
                        input_tokens = excluded.input_tokens,
                        output_tokens = excluded.output_tokens,
                        thinking_tokens = excluded.thinking_tokens,
                        cache_read_tokens = excluded.cache_read_tokens,
                        cache_write_5m_tokens = excluded.cache_write_5m_tokens,
                        cache_write_1h_tokens = excluded.cache_write_1h_tokens,
                        synced_at = CASE WHEN ?18 THEN NULL ELSE usage_events.synced_at END"
                ),
                params![
                    machine_id,
                    merged.event_id,
                    merged.tool.as_str(),
                    merged.model,
                    merged.session_id,
                    merged.is_subagent,
                    merged.subagent_id,
                    merged.project,
                    merged.parent_session_id,
                    merged.timestamp.as_microsecond(),
                    to_i64(t.input_tokens),
                    to_i64(t.output_tokens),
                    to_i64(t.thinking_tokens),
                    to_i64(t.cache_read_tokens),
                    to_i64(t.cache_write_5m_tokens),
                    to_i64(t.cache_write_1h_tokens),
                    merged.timestamp.strftime("%Y-%m-%d").to_string(),
                    reset_sync,
                ],
            )?;
        }
        for (tool, session_id) in &touched {
            refresh_session(tx, machine_id, tool, session_id)?;
        }
        Ok(inserted)
    }

    pub fn commit_local_scan_batch(
        &mut self,
        cursor: &SourceCursor,
        events: &[UsageEvent],
    ) -> Result<u64, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let inserted = Self::upsert_events_in_tx(&tx, &self.local_machine_id, events)?;
        tx.execute(
            "INSERT INTO source_cursors (source_path, file_id, byte_offset, last_row_idx,
                checkpoint_json) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (source_path) DO UPDATE SET file_id = excluded.file_id,
                byte_offset = excluded.byte_offset, last_row_idx = excluded.last_row_idx,
                checkpoint_json = excluded.checkpoint_json",
            params![
                cursor.source_path,
                cursor.file_id,
                to_i64(cursor.byte_offset),
                cursor.last_row_idx,
                cursor.checkpoint_json
            ],
        )?;
        tx.commit()?;
        Ok(inserted)
    }

    pub fn ingest_remote_events(
        &mut self,
        machine_id: &str,
        events: &[UsageEvent],
    ) -> Result<u64, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let inserted = Self::upsert_events_in_tx(&tx, machine_id, events)?;
        tx.commit()?;
        Ok(inserted)
    }

    pub fn list_sessions(
        &self,
        machine_id: Option<&str>,
    ) -> Result<Vec<UnifiedSessionRollup>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {SESSION_COLUMNS} FROM sessions WHERE ?1 IS NULL OR machine_id = ?1
             ORDER BY machine_id, tool, session_id"
        ))?;
        let rows = stmt.query_map([machine_id], row_to_session)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn list_usage_events(
        &self,
        machine_id: Option<&str>,
    ) -> Result<Vec<(String, UsageEvent)>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {EVENT_COLUMNS} FROM usage_events WHERE ?1 IS NULL OR machine_id = ?1
             ORDER BY machine_id, timestamp_us, event_id"
        ))?;
        let rows = stmt.query_map([machine_id], row_to_event)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn query_local_events(&self, filter: &QueryFilter) -> Result<Vec<UsageEvent>, StoreError> {
        let subagent = match filter.subagents {
            SubagentFilter::All => None,
            SubagentFilter::OnlySubagents => Some(true),
            SubagentFilter::ExcludeSubagents => Some(false),
        };
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {EVENT_COLUMNS} FROM usage_events
             WHERE machine_id = ?1
                AND (?2 IS NULL OR timestamp_us >= ?2) AND (?3 IS NULL OR timestamp_us <= ?3)
                AND (?4 IS NULL OR tool = ?4) AND (?5 IS NULL OR model = ?5)
                AND (?6 IS NULL OR is_subagent = ?6)
             ORDER BY timestamp_us, event_id"
        ))?;
        let rows = stmt.query_map(
            params![
                self.local_machine_id,
                filter.since.map(Timestamp::as_microsecond),
                filter.until.map(Timestamp::as_microsecond),
                filter.tool.map(|t| t.as_str()),
                filter.model,
                subagent,
            ],
            |r| row_to_event(r).map(|(_, e)| e),
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn list_local_unsynced_events(&self, limit: usize) -> Result<Vec<UsageEvent>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {EVENT_COLUMNS} FROM usage_events
             WHERE machine_id = ?1 AND synced_at IS NULL
             ORDER BY timestamp_us, event_id LIMIT ?2"
        ))?;
        let rows = stmt.query_map(params![self.local_machine_id, limit_param(limit)], |r| {
            row_to_event(r).map(|(_, e)| e)
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn mark_local_events_synced(
        &mut self,
        event_ids: &[String],
        synced_at: Timestamp,
    ) -> Result<(), StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for id in event_ids {
            tx.execute(
                "UPDATE usage_events SET synced_at = ?3 WHERE machine_id = ?1 AND event_id = ?2",
                params![self.local_machine_id, id, synced_at.as_second()],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    fn insert_chunk(
        conn: &Connection,
        machine_id: &str,
        chunk: &NewLocalTraceChunk,
    ) -> rusqlite::Result<()> {
        conn.execute(
            "INSERT INTO trace_chunks (machine_id, tool, session_id, source_hash, seq, sha256,
                blob_key, compressed_bytes, parser_version, captured_at_us, project,
                synced_at_us, indexed_at_us)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, NULL, NULL)
             ON CONFLICT (machine_id, tool, source_hash, seq) DO NOTHING",
            params![
                machine_id,
                chunk.tool.as_str(),
                chunk.session_id,
                chunk.source_hash,
                to_i64(chunk.seq),
                chunk.sha256,
                chunk.blob_key,
                to_i64(chunk.compressed_bytes),
                chunk.parser_version,
                chunk.captured_at_us,
                chunk.project,
            ],
        )?;
        Ok(())
    }

    fn upsert_trace_cursor(conn: &Connection, cursor: &TraceCursor) -> rusqlite::Result<()> {
        conn.execute(
            "INSERT INTO trace_cursors (source_path, file_id, byte_offset, last_row_idx,
                last_meta_idx, next_seq, source_hash) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (source_path) DO UPDATE SET file_id = excluded.file_id,
                byte_offset = excluded.byte_offset, last_row_idx = excluded.last_row_idx,
                last_meta_idx = excluded.last_meta_idx, next_seq = excluded.next_seq,
                source_hash = excluded.source_hash",
            params![
                cursor.source_path,
                cursor.file_id,
                to_i64(cursor.byte_offset),
                cursor.last_row_idx,
                cursor.last_meta_idx,
                to_i64(cursor.next_seq),
                cursor.source_hash,
            ],
        )?;
        Ok(())
    }

    pub fn commit_local_trace_batch(
        &mut self,
        cursor: &TraceCursor,
        chunks: &[NewLocalTraceChunk],
    ) -> Result<(), StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for chunk in chunks {
            Self::insert_chunk(&tx, &self.local_machine_id, chunk)?;
        }
        Self::upsert_trace_cursor(&tx, cursor)?;
        tx.commit()?;
        Ok(())
    }

    pub fn put_remote_trace_chunk(
        &mut self,
        machine_id: &str,
        chunk: &NewLocalTraceChunk,
    ) -> Result<(), StoreError> {
        Self::insert_chunk(&self.conn, machine_id, chunk)?;
        Ok(())
    }

    pub fn list_trace_chunks(
        &self,
        machine_id: Option<&str>,
    ) -> Result<Vec<LocalTraceChunkRecord>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHUNK_COLUMNS} FROM trace_chunks WHERE ?1 IS NULL OR machine_id = ?1
             ORDER BY machine_id, tool, source_hash, seq"
        ))?;
        let rows = stmt.query_map([machine_id], row_to_chunk)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn list_local_unsynced_chunks(
        &self,
        limit: usize,
    ) -> Result<Vec<LocalTraceChunkRecord>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHUNK_COLUMNS} FROM trace_chunks
             WHERE machine_id = ?1 AND synced_at_us IS NULL
             ORDER BY captured_at_us, source_hash, seq LIMIT ?2"
        ))?;
        let rows = stmt.query_map(
            params![self.local_machine_id, limit_param(limit)],
            row_to_chunk,
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn mark_local_chunk_synced(
        &mut self,
        tool: Tool,
        source_hash: &str,
        seq: u64,
        synced_at_us: i64,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE trace_chunks SET synced_at_us = ?5
             WHERE machine_id = ?1 AND tool = ?2 AND source_hash = ?3 AND seq = ?4",
            params![
                self.local_machine_id,
                tool.as_str(),
                source_hash,
                to_i64(seq),
                synced_at_us
            ],
        )?;
        Ok(())
    }

    pub fn get_source_cursor(&self, source_path: &str) -> Result<Option<SourceCursor>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT source_path, file_id, byte_offset, last_row_idx, checkpoint_json
                 FROM source_cursors WHERE source_path = ?1",
                [source_path],
                |r| {
                    Ok(SourceCursor {
                        source_path: r.get(0)?,
                        file_id: r.get(1)?,
                        byte_offset: to_u64(r.get(2)?),
                        last_row_idx: r.get(3)?,
                        checkpoint_json: r.get(4)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn get_trace_cursor(&self, source_path: &str) -> Result<Option<TraceCursor>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT source_path, file_id, byte_offset, last_row_idx, last_meta_idx, next_seq,
                    source_hash
                 FROM trace_cursors WHERE source_path = ?1",
                [source_path],
                row_to_trace_cursor,
            )
            .optional()?)
    }

    pub fn put_trace_cursor(&mut self, cursor: &TraceCursor) -> Result<(), StoreError> {
        Self::upsert_trace_cursor(&self.conn, cursor)?;
        Ok(())
    }

    pub fn purge_expired_local_traces(
        &mut self,
        blobs: &dyn ChunkBlobStore,
        before_us: i64,
    ) -> Result<PurgeReport, StoreError> {
        let expired: Vec<LocalTraceChunkRecord> = {
            let mut stmt = self.conn.prepare(&format!(
                "SELECT {CHUNK_COLUMNS} FROM trace_chunks
                 WHERE machine_id = ?1 AND captured_at_us < ?2
                 ORDER BY captured_at_us, source_hash, seq"
            ))?;
            let rows = stmt.query_map(params![self.local_machine_id, before_us], row_to_chunk)?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut report = PurgeReport::default();
        for chunk in expired {
            blobs
                .delete(&chunk.blob_key)
                .map_err(|e| StoreError::Other(e.to_string()))?;
            let tx = self
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let key = params![
                chunk.machine_id,
                chunk.tool.as_str(),
                chunk.source_hash,
                to_i64(chunk.seq)
            ];
            tx.execute(
                "DELETE FROM trace_fts
                 WHERE machine_id = ?1 AND tool = ?2 AND source_hash = ?3 AND seq = ?4",
                key,
            )?;
            tx.execute(
                "DELETE FROM trace_chunks
                 WHERE machine_id = ?1 AND tool = ?2 AND source_hash = ?3 AND seq = ?4",
                key,
            )?;
            tx.commit()?;
            report.chunks_deleted += 1;
        }
        Ok(report)
    }

    pub fn reset_local_sync_state(&mut self) -> Result<ResyncReport, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let events = tx.execute(
            "UPDATE usage_events SET synced_at = NULL WHERE machine_id = ?1",
            [&self.local_machine_id],
        )?;
        let chunks = tx.execute(
            "UPDATE trace_chunks SET synced_at_us = NULL WHERE machine_id = ?1",
            [&self.local_machine_id],
        )?;
        tx.commit()?;
        Ok(ResyncReport {
            events_reset: u64::try_from(events).unwrap_or(u64::MAX),
            chunks_reset: u64::try_from(chunks).unwrap_or(u64::MAX),
        })
    }
}
