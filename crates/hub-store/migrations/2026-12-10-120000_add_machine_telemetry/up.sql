ALTER TABLE machines ADD COLUMN os TEXT;
ALTER TABLE machines ADD COLUMN arch TEXT;
ALTER TABLE machines ADD COLUMN agent_version TEXT;
ALTER TABLE machines ADD COLUMN last_seen_at_us BIGINT;
