CREATE TABLE usage_events (
    machine_id TEXT NOT NULL REFERENCES machines (machine_id),
    event_id TEXT NOT NULL,
    tool TEXT NOT NULL,
    event_json TEXT NOT NULL,
    PRIMARY KEY (machine_id, event_id)
);
