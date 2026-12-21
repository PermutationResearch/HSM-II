CREATE TABLE IF NOT EXISTS raw_sources (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    scope_key TEXT NOT NULL,
    receipt_json TEXT NOT NULL,
    recorded_us INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS raw_sources_scope ON raw_sources(scope_key,sequence);
CREATE TABLE IF NOT EXISTS extraction_receipts (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    source_id TEXT NOT NULL REFERENCES raw_sources(id),
    receipt_json TEXT NOT NULL
);
CREATE TRIGGER IF NOT EXISTS raw_sources_no_update BEFORE UPDATE ON raw_sources
    BEGIN SELECT RAISE(ABORT,'raw source history is append-only'); END;
CREATE TRIGGER IF NOT EXISTS raw_sources_no_delete BEFORE DELETE ON raw_sources
    BEGIN SELECT RAISE(ABORT,'raw source history is append-only'); END;
CREATE TRIGGER IF NOT EXISTS extraction_no_update BEFORE UPDATE ON extraction_receipts
    BEGIN SELECT RAISE(ABORT,'extraction history is append-only'); END;
CREATE TRIGGER IF NOT EXISTS extraction_no_delete BEFORE DELETE ON extraction_receipts
    BEGIN SELECT RAISE(ABORT,'extraction history is append-only'); END;
