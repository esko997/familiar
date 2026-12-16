CREATE TABLE IF NOT EXISTS turns (
    seq INTEGER PRIMARY KEY,
    thread TEXT NOT NULL,
    id TEXT NOT NULL UNIQUE,
    prompt TEXT NOT NULL,
    answer TEXT NOT NULL,
    request_key TEXT UNIQUE,
    starts_thread INTEGER NOT NULL,
    created INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX IF NOT EXISTS turns_thread ON turns(thread,seq);

-- Additive for stores created before web search. Snippets are transient.
CREATE TABLE IF NOT EXISTS turn_sources (
    turn_id TEXT PRIMARY KEY REFERENCES turns(id) ON DELETE CASCADE,
    payload TEXT NOT NULL
);
