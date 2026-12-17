CREATE TABLE IF NOT EXISTS hub_owner (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    user_id TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    email TEXT NOT NULL,
    password_hash TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS setup_code (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    digest BLOB NOT NULL,
    expires_at_us BIGINT NOT NULL
);
CREATE TABLE IF NOT EXISTS browser_sessions (
    id TEXT PRIMARY KEY NOT NULL,
    user_id TEXT NOT NULL REFERENCES hub_owner(user_id),
    digest BLOB NOT NULL UNIQUE,
    browser TEXT NOT NULL,
    os TEXT NOT NULL,
    last_active_at_us BIGINT NOT NULL,
    expires_at_us BIGINT NOT NULL
);
CREATE TABLE IF NOT EXISTS query_tokens (
    token_id TEXT PRIMARY KEY NOT NULL,
    label TEXT NOT NULL,
    scope TEXT NOT NULL CHECK (scope IN ('analytics', 'analytics+traces')),
    token_hash BLOB NOT NULL UNIQUE,
    created_at_us BIGINT NOT NULL,
    last_used_at_us BIGINT,
    revoked_at_us BIGINT
);
