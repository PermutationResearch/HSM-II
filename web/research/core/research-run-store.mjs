// Durable record of research runs. Local SQLite stands behind this interface for now; the plan's
// PostgreSQL journal is not met here. A receipt exists only after the commit has returned.
import { chmodSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { randomUUID } from 'node:crypto';
import { canonicalJson, sha256, snapshotIntact } from './evidence-snapshot.mjs';

export const RECEIPT_SCHEMA = 'research-run-receipt/v1';
const RUN_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

const SCHEMA = `
CREATE TABLE IF NOT EXISTS research_runs(
  id TEXT PRIMARY KEY, thread_id TEXT, question TEXT NOT NULL, tool TEXT NOT NULL, args TEXT NOT NULL,
  limits TEXT NOT NULL, status TEXT NOT NULL CHECK(status IN('open','committed','failed')),
  created_at_ms INTEGER NOT NULL, failure TEXT);
CREATE TABLE IF NOT EXISTS evidence_snapshots(id TEXT PRIMARY KEY, body TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS run_snapshots(
  run_id TEXT NOT NULL REFERENCES research_runs(id), snapshot_id TEXT NOT NULL REFERENCES evidence_snapshots(id),
  role TEXT NOT NULL, PRIMARY KEY(run_id, role));
CREATE TABLE IF NOT EXISTS run_calculations(
  run_id TEXT PRIMARY KEY REFERENCES research_runs(id), calc_id TEXT NOT NULL, calc_version TEXT NOT NULL,
  output TEXT NOT NULL, output_sha256 TEXT NOT NULL, render_sha256 TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS run_receipts(
  id TEXT PRIMARY KEY, run_id TEXT NOT NULL UNIQUE REFERENCES research_runs(id), body TEXT NOT NULL);
CREATE TRIGGER IF NOT EXISTS evidence_no_update BEFORE UPDATE ON evidence_snapshots BEGIN SELECT RAISE(ABORT,'evidence snapshots are immutable'); END;
CREATE TRIGGER IF NOT EXISTS evidence_no_delete BEFORE DELETE ON evidence_snapshots BEGIN SELECT RAISE(ABORT,'evidence snapshots are immutable'); END;
CREATE TRIGGER IF NOT EXISTS run_snapshots_no_update BEFORE UPDATE ON run_snapshots BEGIN SELECT RAISE(ABORT,'run evidence is immutable'); END;
CREATE TRIGGER IF NOT EXISTS run_snapshots_no_delete BEFORE DELETE ON run_snapshots BEGIN SELECT RAISE(ABORT,'run evidence is immutable'); END;
CREATE TRIGGER IF NOT EXISTS calculations_no_update BEFORE UPDATE ON run_calculations BEGIN SELECT RAISE(ABORT,'run calculations are immutable'); END;
CREATE TRIGGER IF NOT EXISTS calculations_no_delete BEFORE DELETE ON run_calculations BEGIN SELECT RAISE(ABORT,'run calculations are immutable'); END;
CREATE TRIGGER IF NOT EXISTS receipts_no_update BEFORE UPDATE ON run_receipts BEGIN SELECT RAISE(ABORT,'run receipts are immutable'); END;
CREATE TRIGGER IF NOT EXISTS receipts_no_delete BEFORE DELETE ON run_receipts BEGIN SELECT RAISE(ABORT,'run receipts are immutable'); END;
CREATE TRIGGER IF NOT EXISTS runs_settled BEFORE UPDATE ON research_runs WHEN OLD.status <> 'open' BEGIN SELECT RAISE(ABORT,'a settled run cannot change'); END;
CREATE TRIGGER IF NOT EXISTS runs_no_delete BEFORE DELETE ON research_runs BEGIN SELECT RAISE(ABORT,'research runs are retained'); END;`;

export function openRunStore({ home, now = () => Date.now() }) {
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const path = join(home, 'research-runs.sqlite');
  const db = new DatabaseSync(path);
  chmodSync(path, 0o600);
  db.exec('PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;');
  db.exec(SCHEMA);

  function inTransaction(work) {
    db.exec('BEGIN IMMEDIATE');
    try {
      const result = work();
      db.exec('COMMIT');
      return result;
    } catch (error) {
      db.exec('ROLLBACK');
      throw error;
    }
  }

  function requireOpen(runId) {
    const row = db.prepare('SELECT status FROM research_runs WHERE id=?').get(runId);
    if (!row) throw new Error('Unknown research run');
    if (row.status !== 'open') throw new Error(`Research run is already ${row.status}`);
  }

  function createRun({ threadId = null, question, tool, args, limits }) {
    if (typeof question !== 'string' || !question.trim()) throw new TypeError('A run needs its question');
    const id = randomUUID();
    db.prepare("INSERT INTO research_runs(id,thread_id,question,tool,args,limits,status,created_at_ms) VALUES(?,?,?,?,?,?,'open',?)")
      .run(id, threadId, question, tool, canonicalJson(args), canonicalJson(limits), now());
    return id;
  }

  function addSnapshot(runId, role, snapshot) {
    if (!snapshotIntact(snapshot)) throw new Error('Snapshot does not match its id');
    inTransaction(() => {
      requireOpen(runId);
      const { id, ...body } = snapshot;
      db.prepare('INSERT OR IGNORE INTO evidence_snapshots(id,body) VALUES(?,?)').run(id, canonicalJson(body));
      db.prepare('INSERT INTO run_snapshots(run_id,snapshot_id,role) VALUES(?,?,?)').run(runId, id, role);
    });
  }

  // Everything the receipt names lands in one transaction, and the receipt comes back only after it commits.
  function commit(runId, { calculation, render, renderVersion }) {
    return inTransaction(() => {
      requireOpen(runId);
      const snapshot_ids = db.prepare('SELECT snapshot_id FROM run_snapshots WHERE run_id=? ORDER BY role').all(runId).map(row => row.snapshot_id);
      const output = canonicalJson(calculation), output_sha256 = sha256(output), render_sha256 = sha256(canonicalJson(render));
      db.prepare('INSERT INTO run_calculations(run_id,calc_id,calc_version,output,output_sha256,render_sha256) VALUES(?,?,?,?,?,?)')
        .run(runId, calculation.calc_id, calculation.calc_version, output, output_sha256, render_sha256);
      const body = { schema: RECEIPT_SCHEMA, run_id: runId, snapshot_ids, calc_id: calculation.calc_id, calc_version: calculation.calc_version, output_sha256, render_sha256, ...(renderVersion === undefined ? {} : { render_version: renderVersion }), committed_at_ms: now(), store: 'local-sqlite', durability: 'synchronous-full' };
      const id = sha256(canonicalJson(body));
      db.prepare('INSERT INTO run_receipts(id,run_id,body) VALUES(?,?,?)').run(id, runId, canonicalJson(body));
      db.prepare("UPDATE research_runs SET status='committed' WHERE id=?").run(runId);
      return { id, ...body };
    });
  }

  function fail(runId, message) {
    db.prepare("UPDATE research_runs SET status='failed', failure=? WHERE id=? AND status='open'").run(String(message).slice(0, 500), runId);
  }

  function readRun(runId) {
    if (typeof runId !== 'string' || !RUN_ID.test(runId)) throw new Error('Invalid research run id');
    const run = db.prepare('SELECT * FROM research_runs WHERE id=?').get(runId);
    if (!run) throw new Error('Unknown research run');
    const snapshots = {};
    for (const row of db.prepare('SELECT r.role,e.id,e.body FROM run_snapshots r JOIN evidence_snapshots e ON e.id=r.snapshot_id WHERE r.run_id=?').all(runId)) {
      snapshots[row.role] = { id: row.id, ...JSON.parse(row.body) };
    }
    const calculation = db.prepare('SELECT * FROM run_calculations WHERE run_id=?').get(runId) ?? null;
    const receiptRow = db.prepare('SELECT id,body FROM run_receipts WHERE run_id=?').get(runId);
    return {
      run: { ...run, args: JSON.parse(run.args), limits: JSON.parse(run.limits) },
      snapshots,
      calculation: calculation && { ...calculation, output: JSON.parse(calculation.output) },
      receipt: receiptRow ? { id: receiptRow.id, ...JSON.parse(receiptRow.body) } : null,
    };
  }

  const close = () => { if (db.isOpen) db.close(); };
  return { createRun, addSnapshot, commit, fail, readRun, close, path };
}
