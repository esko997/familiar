-- The thread key is a hash of the peer, daemon incarnation and session ref.
-- Round changes are distinct from reusing a tab or starting a fresh session.
CREATE TABLE IF NOT EXISTS work_threads (
    thread TEXT PRIMARY KEY,
    peer TEXT NOT NULL, project TEXT NOT NULL, tab TEXT NOT NULL, label TEXT NOT NULL,
    round TEXT NOT NULL, state TEXT NOT NULL,
    changed INTEGER NOT NULL DEFAULT (unixepoch()),
    observed INTEGER NOT NULL DEFAULT (unixepoch()),
    checked INTEGER, report TEXT, retry INTEGER NOT NULL DEFAULT 0,
    initiative TEXT NOT NULL DEFAULT 'quiet' CHECK (initiative IN ('quiet','catch_up','notify'))
);
CREATE TABLE IF NOT EXISTS work_updates (
    id TEXT PRIMARY KEY, thread TEXT NOT NULL REFERENCES work_threads(thread) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('progress','decision','open')),
    body TEXT NOT NULL, seen INTEGER NOT NULL DEFAULT (unixepoch()),
    round TEXT NOT NULL, report TEXT NOT NULL, topic TEXT,
    project TEXT NOT NULL, tab TEXT NOT NULL, label TEXT NOT NULL,
    UNIQUE(thread,report,kind,body)
);
CREATE INDEX IF NOT EXISTS work_by_thread ON work_updates(thread,kind,seen);
CREATE INDEX IF NOT EXISTS work_by_date ON work_updates(seen);
CREATE INDEX IF NOT EXISTS work_by_kind ON work_updates(kind,seen);
-- A forgotten sentence must not be imported again from overlapping windows.
-- Retain only a per-thread fingerprint. No forgotten content is copied here.
CREATE TABLE IF NOT EXISTS work_forgotten (
    thread TEXT NOT NULL REFERENCES work_threads(thread) ON DELETE CASCADE,
    fingerprint TEXT NOT NULL, PRIMARY KEY(thread,fingerprint)
);
CREATE TABLE IF NOT EXISTS work_notices (
    id TEXT PRIMARY KEY, thread TEXT NOT NULL UNIQUE REFERENCES work_threads(thread) ON DELETE CASCADE,
    state TEXT NOT NULL, created INTEGER NOT NULL DEFAULT (unixepoch())
);
-- Short-lived order and provenance. Never store open prompt text or options.
CREATE TABLE IF NOT EXISTS work_focus (
    turn_id TEXT PRIMARY KEY REFERENCES turns(id) ON DELETE CASCADE,
    refs TEXT NOT NULL,
    created INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE TABLE IF NOT EXISTS familiar_preferences (
    name TEXT PRIMARY KEY, value TEXT NOT NULL, owner TEXT NOT NULL,
    changed INTEGER NOT NULL DEFAULT (unixepoch())
);
