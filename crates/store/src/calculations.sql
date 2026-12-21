-- Replacing an event must not change the order in which machines reported it.
CREATE TABLE IF NOT EXISTS usage_receipts (
    receipt INTEGER PRIMARY KEY,
    machine TEXT NOT NULL,
    event TEXT NOT NULL,
    original INTEGER NOT NULL DEFAULT 0,
    UNIQUE(machine,event)
);
CREATE INDEX IF NOT EXISTS response_copies ON usage_events(tool,response_hash)
    WHERE response_hash IS NOT NULL;
CREATE TABLE IF NOT EXISTS usage_replacements (
    machine TEXT NOT NULL,
    old_id TEXT NOT NULL,
    replacements TEXT NOT NULL,
    pending INTEGER NOT NULL,
    PRIMARY KEY(machine,old_id)
);
CREATE TABLE IF NOT EXISTS rate_history (
    model TEXT NOT NULL,
    observed INTEGER NOT NULL,
    card TEXT NOT NULL,
    PRIMARY KEY(model,observed)
);
CREATE TABLE IF NOT EXISTS plan_usage (
    tool TEXT NOT NULL,
    minutes INTEGER NOT NULL,
    resets INTEGER NOT NULL,
    observed INTEGER NOT NULL,
    used_bps INTEGER NOT NULL,
    PRIMARY KEY(tool, minutes, resets, observed)
) WITHOUT ROWID;
