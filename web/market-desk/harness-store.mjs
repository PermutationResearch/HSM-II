// Point-in-time observation store for the paper-trading harness.
// Every input is saved with the time it was observed at the source (observed_at) and the time this process
// learned it (fetched_at). asOf()/history() only see rows fetched at or before the decision time, so replaying a
// decision can never use information that arrived later. Times are Unix seconds.
import { DatabaseSync } from 'node:sqlite';
import { createHash } from 'node:crypto';
import { mkdirSync } from 'node:fs';
import { dirname } from 'node:path';

export const HARNESS_STORE_SCHEMA = 'harness-store/v1';

const SCHEMA = `
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS observations (
  id INTEGER PRIMARY KEY, source TEXT NOT NULL, kind TEXT NOT NULL, key TEXT NOT NULL,
  observed_at REAL NOT NULL, fetched_at REAL NOT NULL, max_age_s REAL NOT NULL, value TEXT NOT NULL,
  UNIQUE (source, kind, key, observed_at));
CREATE INDEX IF NOT EXISTS observations_lookup ON observations (kind, key, fetched_at);
CREATE TABLE IF NOT EXISTS decisions (
  id INTEGER PRIMARY KEY, at REAL NOT NULL, signal TEXT NOT NULL, key TEXT NOT NULL, action TEXT NOT NULL,
  status TEXT NOT NULL, reasons TEXT NOT NULL, inputs TEXT NOT NULL, input_digest TEXT NOT NULL, detail TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS decisions_at ON decisions (at);
CREATE TABLE IF NOT EXISTS state (key TEXT PRIMARY KEY, value TEXT NOT NULL);`;

const finite = v => typeof v === 'number' && Number.isFinite(v);

function row(r, at) {
  if (!r) return null;
  const age = at - r.observed_at;
  return { id: r.id, source: r.source, kind: r.kind, key: r.key, observed_at: r.observed_at, fetched_at: r.fetched_at,
    max_age_s: r.max_age_s, age_s: age, fresh: age >= -60 && age <= r.max_age_s, value: JSON.parse(r.value) };
}

export function openHarnessStore(path = ':memory:') {
  if (path !== ':memory:') mkdirSync(dirname(path), { recursive: true });
  const db = new DatabaseSync(path);
  db.exec('PRAGMA journal_mode = WAL; PRAGMA busy_timeout = 5000;');
  db.exec(SCHEMA);
  db.prepare('INSERT OR IGNORE INTO meta (key, value) VALUES (?, ?)').run('schema', HARNESS_STORE_SCHEMA);
  const insert = db.prepare(`INSERT OR IGNORE INTO observations (source, kind, key, observed_at, fetched_at, max_age_s, value)
    VALUES (?, ?, ?, ?, ?, ?, ?)`);
  const existing = db.prepare('SELECT id FROM observations WHERE source = ? AND kind = ? AND key = ? AND observed_at = ?');
  const latest = db.prepare(`SELECT * FROM observations WHERE kind = ? AND key = ? AND fetched_at <= ? AND observed_at <= ?
    ORDER BY observed_at DESC, fetched_at DESC LIMIT 1`);
  const span = db.prepare(`SELECT * FROM observations WHERE kind = ? AND key = ? AND fetched_at <= ? AND observed_at >= ? AND observed_at <= ?
    ORDER BY observed_at ASC`);
  const keys = db.prepare('SELECT DISTINCT key FROM observations WHERE kind = ? AND fetched_at <= ? AND observed_at >= ?');
  const addDecision = db.prepare(`INSERT INTO decisions (at, signal, key, action, status, reasons, inputs, input_digest, detail)
    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)`);
  const getState = db.prepare('SELECT value FROM state WHERE key = ?');
  const putState = db.prepare('INSERT INTO state (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value');

  return {
    db,
    /** Saves observations; duplicates of (source, kind, key, observed_at) keep the first copy. Returns ids. */
    record(observations) {
      const ids = [];
      db.exec('BEGIN');
      try {
        for (const o of observations) {
          if (!o || typeof o.source !== 'string' || typeof o.kind !== 'string' || typeof o.key !== 'string'
            || !finite(o.observed_at) || !finite(o.fetched_at) || !finite(o.max_age_s) || o.max_age_s <= 0 || o.value === undefined)
            throw new TypeError(`Invalid observation ${JSON.stringify(o)?.slice(0, 160)}`);
          if (o.observed_at > o.fetched_at + 60) throw new RangeError(`Observation from the future: ${o.kind}/${o.key}`);
          const result = insert.run(o.source, o.kind, o.key, o.observed_at, o.fetched_at, o.max_age_s, JSON.stringify(o.value));
          ids.push(result.changes ? Number(result.lastInsertRowid) : existing.get(o.source, o.kind, o.key, o.observed_at).id);
        }
        db.exec('COMMIT');
      } catch (failure) { db.exec('ROLLBACK'); throw failure; }
      return ids;
    },
    /** Latest observation of kind/key known at `at` (fetched_at <= at), or null. */
    asOf(kind, key, at) { return row(latest.get(kind, key, at, at + 60), at); },
    /** Observations of kind/key observed in [since, at] and known at `at`, oldest first. */
    history(kind, key, at, since) { return span.all(kind, key, at, since, at + 60).map(r => row(r, at)); },
    keys(kind, at, since = 0) { return keys.all(kind, at, since).map(r => r.key); },
    /** Appends a decision receipt; inputs are observation ids, digested with their stored values. */
    decide({ at, signal, key, action, status, reasons = [], inputs = [], detail = {} }) {
      const values = inputs.length
        ? db.prepare(`SELECT id, value FROM observations WHERE id IN (${inputs.map(() => '?').join(',')}) ORDER BY id`).all(...inputs) : [];
      const digest = createHash('sha256').update(JSON.stringify(values)).digest('hex');
      const result = addDecision.run(at, signal, key, action, status, JSON.stringify(reasons), JSON.stringify(inputs), digest, JSON.stringify(detail));
      return Number(result.lastInsertRowid);
    },
    decisions(since = 0) {
      return db.prepare('SELECT * FROM decisions WHERE at >= ? ORDER BY id').all(since)
        .map(d => ({ ...d, reasons: JSON.parse(d.reasons), inputs: JSON.parse(d.inputs), detail: JSON.parse(d.detail) }));
    },
    getState(key, fallback = null) { const r = getState.get(key); return r ? JSON.parse(r.value) : fallback; },
    setState(key, value) { putState.run(key, JSON.stringify(value)); },
    /** Deletes high-frequency rows observed before `before`; receipts keep their digests. */
    prune(kinds, before) {
      let removed = 0;
      for (const kind of kinds) removed += Number(db.prepare('DELETE FROM observations WHERE kind = ? AND observed_at < ?').run(kind, before).changes);
      return removed;
    },
    close() { db.close(); },
  };
}
