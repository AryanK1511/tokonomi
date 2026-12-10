ALTER TABLE usage_events ADD COLUMN project TEXT;
ALTER TABLE usage_events ADD COLUMN parent_session_id TEXT;

CREATE TABLE trace_cursors (
    source_path TEXT PRIMARY KEY NOT NULL,
    file_id TEXT,
    byte_offset BIGINT NOT NULL,
    last_row_idx BIGINT,
    last_meta_idx BIGINT,
    next_seq BIGINT NOT NULL,
    source_hash TEXT NOT NULL
);
