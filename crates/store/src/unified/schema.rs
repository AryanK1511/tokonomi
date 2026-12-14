use std::str::FromStr;

use rusqlite::Row;
use tokonomi_core::model::{TokenCounts, Tool};
use tokonomi_core::num::to_u64;

pub(super) const INTEGRATIONS_VERSION: &str = "20261213000002";
pub(super) const INTEGRATIONS_SQL: &str = "
ALTER TABLE usage_events ADD COLUMN provider TEXT;
ALTER TABLE usage_events ADD COLUMN response_hash TEXT;
CREATE TABLE integration_inventory (
 machine_id TEXT NOT NULL REFERENCES machines(machine_id),
 integration_id TEXT NOT NULL,
 metadata TEXT NOT NULL,
 advertised INTEGER NOT NULL,
 PRIMARY KEY(machine_id, integration_id)
);
CREATE TABLE account_connections (
 account_id TEXT PRIMARY KEY NOT NULL,
 provider TEXT NOT NULL,
 scope_id TEXT,
 credential_id TEXT,
 status TEXT NOT NULL,
 last_attempt_us INTEGER,
 last_success_us INTEGER,
 measurements TEXT NOT NULL DEFAULT '[]'
);
CREATE TABLE account_observations (
 account_id TEXT NOT NULL, provider TEXT NOT NULL, scope_id TEXT, at_us INTEGER NOT NULL, measurements TEXT NOT NULL
);
CREATE INDEX idx_account_history ON account_observations(account_id,provider,scope_id,at_us);";
pub(super) const CAPTURE_REDACTION_VERSION: &str = "20261213000001";
pub const UNIFIED_SCHEMA_VERSION: &str = "20261211000000";

pub(super) const MIGRATIONS_TABLE_SQL: &str = "
CREATE TABLE IF NOT EXISTS __diesel_schema_migrations (
    version VARCHAR(50) PRIMARY KEY NOT NULL,
    run_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
);";

pub(super) const UNIFIED_SCHEMA_SQL: &str = "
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

pub(super) fn limit_param(limit: usize) -> i64 {
    i64::try_from(limit).unwrap_or(i64::MAX)
}

pub(super) fn parse_tool(raw: &str) -> rusqlite::Result<Tool> {
    Tool::from_str(raw).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            format!("unknown tool `{raw}`: {err}").into(),
        )
    })
}

pub(super) fn tokens_at(row: &Row<'_>, first: usize) -> rusqlite::Result<TokenCounts> {
    Ok(TokenCounts {
        input_tokens: to_u64(row.get(first)?),
        output_tokens: to_u64(row.get(first + 1)?),
        thinking_tokens: to_u64(row.get(first + 2)?),
        cache_read_tokens: to_u64(row.get(first + 3)?),
        cache_write_5m_tokens: to_u64(row.get(first + 4)?),
        cache_write_1h_tokens: to_u64(row.get(first + 5)?),
    })
}
