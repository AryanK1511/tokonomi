-- Title metadata has the lifetime and sync eligibility of its source chunk.
-- A NULL title records a completed pass over a chunk without a title.
CREATE TABLE IF NOT EXISTS trace_titles (
    machine_id TEXT NOT NULL,
    tool TEXT NOT NULL,
    source_hash TEXT NOT NULL,
    seq BIGINT NOT NULL,
    title TEXT,
    custom INTEGER NOT NULL,
    PRIMARY KEY (machine_id, tool, source_hash, seq),
    FOREIGN KEY (machine_id, tool, source_hash, seq)
        REFERENCES trace_chunks(machine_id, tool, source_hash, seq) ON DELETE CASCADE
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS named_traces ON trace_titles(machine_id, tool)
    WHERE title IS NOT NULL;
