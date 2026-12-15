-- Frozen pre-registry schema from 0c09003.

CREATE TABLE IF NOT EXISTS __diesel_schema_migrations (
    version VARCHAR(50) PRIMARY KEY NOT NULL,
    run_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
);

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
);
ALTER TABLE trace_chunks ADD COLUMN capture_pattern_hashes TEXT;
INSERT INTO __diesel_schema_migrations(version) VALUES ('20261211000000'),('20261213000001');
INSERT INTO machines(machine_id,hostname,is_local,created_at_us) VALUES('m_legacy','legacy',1,1);
INSERT INTO usage_events VALUES ('m_legacy','event','codex','model','s',0,NULL,'project',NULL,1000000,'1970-01-01',1,2,3,4,5,6,1200000);
INSERT INTO sessions VALUES ('m_legacy','codex','s','project',NULL,0,1000000,1000000,1,1,2,3,4,5,6);
INSERT INTO source_cursors VALUES('old.jsonl','inode',37,NULL,'{"session_id":"s"}');
INSERT INTO trace_cursors VALUES('old.jsonl','inode',37,NULL,NULL,1,printf('%064d',1));
INSERT INTO trace_chunks(machine_id,tool,source_hash,seq,session_id,sha256,blob_key,compressed_bytes,parser_version,captured_at_us,synced_at_us)
VALUES('m_legacy','codex',printf('%064d',1),0,'s',printf('%064d',2),'traces/m_legacy/codex/'||printf('%064d',1)||'/00000000.zst',30,1,500000,1500000);
