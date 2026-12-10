CREATE TABLE hub_usage_events (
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
    PRIMARY KEY (machine_id, event_id)
);

CREATE INDEX idx_hub_usage_events_session
    ON hub_usage_events (machine_id, tool, session_id);

CREATE INDEX idx_hub_usage_events_time
    ON hub_usage_events (timestamp_us, tool, model);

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
    indexed_at_us BIGINT,
    PRIMARY KEY (machine_id, tool, source_hash, seq)
);

CREATE INDEX idx_trace_chunks_session ON trace_chunks (machine_id, tool, session_id);

CREATE INDEX idx_trace_chunks_unindexed ON trace_chunks (indexed_at_us)
    WHERE indexed_at_us IS NULL;

CREATE VIRTUAL TABLE trace_fts USING fts5(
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
