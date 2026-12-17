-- Keep only duplicate identities. Receipt order, tokens and ownership are
-- always read from the live rows, including copies outside the report range.
CREATE TEMP TABLE IF NOT EXISTS credit_keys(tool TEXT, response_hash TEXT);
CREATE TEMP TABLE IF NOT EXISTS credit_version(version INTEGER);

-- data_version covers commits from other connections. Writes on this
-- connection need explicit invalidation, but browser activity does not.
-- REPLACE can remove a hashed row even if the new row has no hash.
CREATE TEMP TRIGGER IF NOT EXISTS credit_insert AFTER INSERT ON main.usage_events
BEGIN DELETE FROM credit_version; END;
CREATE TEMP TRIGGER IF NOT EXISTS credit_delete AFTER DELETE ON main.usage_events
BEGIN DELETE FROM credit_version; END;
CREATE TEMP TRIGGER IF NOT EXISTS credit_update AFTER UPDATE OF tool,response_hash ON main.usage_events
BEGIN DELETE FROM credit_version; END;
