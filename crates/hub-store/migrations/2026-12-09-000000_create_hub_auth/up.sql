CREATE TABLE machines (
    machine_id TEXT PRIMARY KEY NOT NULL,
    hostname TEXT NOT NULL,
    secret_hash BLOB NOT NULL UNIQUE,
    created_at_us BIGINT NOT NULL,
    revoked_at_us BIGINT
);

CREATE TABLE join_tokens (
    token_hash BLOB PRIMARY KEY NOT NULL,
    machine_id TEXT REFERENCES machines (machine_id),
    created_at_us BIGINT NOT NULL,
    expires_at_us BIGINT NOT NULL,
    consumed_at_us BIGINT
);
