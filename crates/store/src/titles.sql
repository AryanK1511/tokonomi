-- Title metadata has the lifetime and sync eligibility of its source chunk.
-- A NULL title at revision zero marks a scanned chunk. Later NULLs are explicit removals.
CREATE TABLE IF NOT EXISTS trace_titles (
    machine_id TEXT NOT NULL,
    tool TEXT NOT NULL,
    source_hash TEXT NOT NULL,
    seq BIGINT NOT NULL,
    title TEXT,
    custom INTEGER NOT NULL,
    revision INTEGER NOT NULL DEFAULT 0,
    pending INTEGER NOT NULL DEFAULT 0,
    generated TEXT,
    PRIMARY KEY (machine_id, tool, source_hash, seq),
    FOREIGN KEY (machine_id, tool, source_hash, seq)
        REFERENCES trace_chunks(machine_id, tool, source_hash, seq) ON DELETE CASCADE
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS named_traces ON trace_titles(machine_id, tool)
    WHERE title IS NOT NULL;
