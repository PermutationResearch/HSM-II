// Private catalog checkpoints; individual paper order details stay in the harness journal.
import { existsSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
import { monitorResearch } from './research-forward.mjs';

export function ensureCatalogForward(db) {
  db.exec('CREATE TABLE IF NOT EXISTS catalog_forward (catalog_id TEXT PRIMARY KEY, revision INTEGER NOT NULL DEFAULT 0, monitor_from INTEGER NOT NULL, snapshot TEXT)');
}

export function forwardView(row, now = Date.now() / 1000) {
  const state = row.snapshot ? JSON.parse(row.snapshot) : null;
  if (row.retired) return { status: 'retired', ...(state ? { last: state } : {}) };
  if (!state) return { status: 'not_started' };
  return { ...state, status: now - state.last_checked_at > 300 ? 'stale' : 'monitoring' };
}

export function monitorCatalog(store, path, at) {
  if (!path || !existsSync(path)) return;
  const db = new DatabaseSync(path);
  try {
    ensureCatalogForward(db);
    const rows = db.prepare('SELECT c.*, f.revision, f.monitor_from FROM catalog c LEFT JOIN catalog_forward f ON f.catalog_id = c.id WHERE c.retired = 0').all();
    const insert = db.prepare('INSERT OR IGNORE INTO catalog_forward (catalog_id, monitor_from) VALUES (?, ?)');
    const update = db.prepare('UPDATE catalog_forward SET snapshot = ? WHERE catalog_id = ? AND revision = ?');
    for (const row of rows) {
      const revision = row.revision ?? 0, monitorFrom = row.monitor_from ?? row.saved_at;
      insert.run(row.id, row.saved_at);
      const selection = JSON.parse(row.candidate);
      const report = { status: 'exploratory', symbol: row.symbol, generated_at: monitorFrom,
        interval: { ...JSON.parse(row.interval), catalog_id: row.id, revision }, selection };
      const state = monitorResearch(store, report, at);
      if (!state) continue;
      const snapshot = { started_at: state.started_at, last_checked_at: state.last_checked_at,
        checked: state.checked, firing: state.firing, skipped: state.skipped, closed: state.closed, wins: state.wins,
        gaps: state.gaps, last_signal_at: state.last_signal_at, last_signal: state.last_signal,
        pending: Boolean(state.pending), assumed_fee_trades: state.assumed_fee_trades,
        mean_return_pct: state.closed ? state.total_return_pct / state.closed : null };
      update.run(JSON.stringify(snapshot), row.id, revision);
    }
  } finally { db.close(); }
}
