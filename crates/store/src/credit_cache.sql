-- Created and seeded once under the store's immediate transaction. Only
-- identities are materialized. Ownership still depends on live receipts.
CREATE TABLE credit_keys (
    tool TEXT NOT NULL,
    response_hash TEXT NOT NULL,
    PRIMARY KEY (tool, response_hash)
) WITHOUT ROWID;

INSERT INTO credit_keys
SELECT tool, response_hash FROM usage_events WHERE response_hash IS NOT NULL
GROUP BY tool, response_hash HAVING count(*) > 1;

CREATE TRIGGER credit_insert AFTER INSERT ON usage_events
WHEN NEW.response_hash IS NOT NULL AND EXISTS (
    SELECT 1 FROM usage_events WHERE tool = NEW.tool AND response_hash = NEW.response_hash
    LIMIT 1 OFFSET 1
)
BEGIN
    INSERT OR IGNORE INTO credit_keys VALUES (NEW.tool, NEW.response_hash);
END;

CREATE TRIGGER credit_delete AFTER DELETE ON usage_events
WHEN OLD.response_hash IS NOT NULL
BEGIN
    DELETE FROM credit_keys WHERE tool = OLD.tool AND response_hash = OLD.response_hash
    AND NOT EXISTS (
        SELECT 1 FROM usage_events WHERE tool = OLD.tool AND response_hash = OLD.response_hash
        LIMIT 1 OFFSET 1
    );
END;

CREATE TRIGGER credit_update AFTER UPDATE OF tool, response_hash ON usage_events
WHEN OLD.tool IS NOT NEW.tool OR OLD.response_hash IS NOT NEW.response_hash
BEGIN
    DELETE FROM credit_keys WHERE tool = OLD.tool AND response_hash = OLD.response_hash
    AND NOT EXISTS (
        SELECT 1 FROM usage_events WHERE tool = OLD.tool AND response_hash = OLD.response_hash
        LIMIT 1 OFFSET 1
    );
    INSERT OR IGNORE INTO credit_keys
    SELECT NEW.tool, NEW.response_hash WHERE EXISTS (
        SELECT 1 FROM usage_events WHERE tool = NEW.tool AND response_hash = NEW.response_hash
        LIMIT 1 OFFSET 1
    );
END;
