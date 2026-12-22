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
    profile INTEGER NOT NULL DEFAULT 0,
    pending INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(tool, profile, minutes, resets, observed)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS plan_queue ON plan_usage(observed) WHERE pending=1;
CREATE TABLE IF NOT EXISTS plan_profiles (
    tool TEXT NOT NULL,
    since INTEGER NOT NULL,
    profile INTEGER NOT NULL,
    share INTEGER NOT NULL,
    PRIMARY KEY(tool, since)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS status_line (
    singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
    seen INTEGER NOT NULL,
    supplied INTEGER NOT NULL
);
