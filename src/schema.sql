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

-- Legacy request keys remain in turns. Each additional client has its own
-- namespace, including when a retry key collides with a pre-upgrade key.
CREATE TABLE IF NOT EXISTS device_requests (
    owner TEXT NOT NULL,
    request_key TEXT NOT NULL,
    turn_id TEXT NOT NULL REFERENCES turns(id) ON DELETE CASCADE,
    PRIMARY KEY (owner, request_key)
);

-- An image request and its acknowledgement commit together. Retired results
-- keep their job IDs so a retried request cannot start another render.
CREATE TABLE IF NOT EXISTS image_jobs (
    turn_id TEXT PRIMARY KEY REFERENCES turns(id) ON DELETE CASCADE,
    state TEXT NOT NULL CHECK (state IN ('queued','rendering','ready','failed','expired')),
    finished INTEGER,
    png BLOB
);
CREATE INDEX IF NOT EXISTS image_states ON image_jobs(state);

-- Only metadata and an optional retry fingerprint, never proposed text.
CREATE TABLE IF NOT EXISTS private_turns (
    turn_id TEXT PRIMARY KEY REFERENCES turns(id) ON DELETE CASCADE,
    digest BLOB NOT NULL
);

-- Transient context is re-authorized and selected on each request.
CREATE TABLE IF NOT EXISTS handoffs (
    turn_id TEXT PRIMARY KEY REFERENCES turns(id) ON DELETE CASCADE,
    source TEXT NOT NULL REFERENCES turns(id) ON DELETE CASCADE
);

-- Explicit, per-conversation hosted mode. No prompts or assistant replies.
CREATE TABLE IF NOT EXISTS assistant_routes (
    owner TEXT NOT NULL,
    thread TEXT NOT NULL,
    assistant TEXT NOT NULL CHECK(assistant IN ('codex','agy','claude')),
    PRIMARY KEY(owner,thread)
);

-- Bounded local outbox for confirmed facts, drained into the mounted space.
CREATE TABLE IF NOT EXISTS memory_outbox (
    id TEXT PRIMARY KEY NOT NULL,
    body TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS daily_briefings (
    day TEXT PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    body TEXT NOT NULL,
    created INTEGER NOT NULL DEFAULT (unixepoch()),
    acknowledged INTEGER NOT NULL DEFAULT 0
);

-- Familiar's own dedicated personal memory store (separate from SilverBullet
-- engineering notes and SIDE2 work digests).
CREATE TABLE IF NOT EXISTS personal_memories (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL DEFAULT 'fact',
    topic TEXT NOT NULL DEFAULT '',
    body TEXT NOT NULL,
    created INTEGER NOT NULL DEFAULT (unixepoch()),
    updated INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX IF NOT EXISTS personal_memories_updated ON personal_memories(updated DESC);
