CREATE TABLE usage_events (
    event_id TEXT PRIMARY KEY NOT NULL,
    tool TEXT NOT NULL,
    model TEXT NOT NULL,
    session_id TEXT NOT NULL,
    is_subagent BOOLEAN NOT NULL,
    subagent_id TEXT,
    timestamp_us BIGINT NOT NULL,
    day_utc TEXT NOT NULL,
    input_tokens BIGINT NOT NULL,
    output_tokens BIGINT NOT NULL,
    thinking_tokens BIGINT NOT NULL,
    cache_read_tokens BIGINT NOT NULL,
    cache_write_5m_tokens BIGINT NOT NULL,
    cache_write_1h_tokens BIGINT NOT NULL,
    synced_at BIGINT
);

CREATE INDEX idx_usage_events_unsynced
    ON usage_events (timestamp_us, event_id)
    WHERE synced_at IS NULL;

CREATE INDEX idx_usage_events_time_dims
    ON usage_events (timestamp_us, tool, model, is_subagent);

CREATE TABLE source_cursors (
    source_path TEXT PRIMARY KEY NOT NULL,
    file_id TEXT,
    byte_offset BIGINT NOT NULL,
    last_row_idx BIGINT,
    checkpoint_json TEXT
);
