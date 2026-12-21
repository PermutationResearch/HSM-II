
CREATE TABLE IF NOT EXISTS evidence (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    version TEXT NOT NULL,
    scope_key TEXT NOT NULL,
    scope_json TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('history','commercial')),
    source_key TEXT NOT NULL UNIQUE,
    item_json TEXT NOT NULL,
    content_digest TEXT NOT NULL,
    occurred_us INTEGER NOT NULL,
    recorded_us INTEGER NOT NULL CHECK (occurred_us <= recorded_us),
    recorded_at TEXT NOT NULL,
    supersedes_id TEXT REFERENCES evidence(id)
);
CREATE INDEX IF NOT EXISTS evidence_scope_time ON evidence(scope_key,recorded_us,occurred_us);
CREATE UNIQUE INDEX IF NOT EXISTS evidence_one_correction ON evidence(supersedes_id)
    WHERE supersedes_id IS NOT NULL;
CREATE TRIGGER IF NOT EXISTS evidence_no_update BEFORE UPDATE ON evidence
    BEGIN SELECT RAISE(ABORT,'evidence is append-only'); END;
CREATE TRIGGER IF NOT EXISTS evidence_no_delete BEFORE DELETE ON evidence
    BEGIN SELECT RAISE(ABORT,'evidence is append-only'); END;
