// Where the owner's journal lives. It is durable private history (calls, pre-mortems, mistake tags, outcomes), so by
// default it sits outside any checkout or worktree, in one home per user:
//   $MARKET_DESK_HOME (default ~/.market-desk)/harness.sqlite, with verified snapshots in backups/.
// A multi-user deployment gives each user their own MARKET_DESK_HOME.
//
// Changing the default never replaces history silently. If the new home has no journal but a legacy one exists
// (runtime/harness.sqlite in this package), opening refuses and names the explicit migration. Migration copies,
// verifies integrity and row counts, and keeps the original renamed, never deleted.
import { spawnSync } from 'node:child_process';
import { chmodSync, copyFileSync, existsSync, mkdirSync, readdirSync, renameSync, statSync, unlinkSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
import { homedir } from 'node:os';
import { dirname, join, resolve } from 'node:path';

export const STORE_FILE = 'harness.sqlite';
export const DEFAULT_KEEP_BACKUPS = 14;
const BACKUP_NAME = /^harness-\d{8}T\d{6}Z\.sqlite$/;

export class LegacyStoreError extends Error {}

export const deskHome = (env = process.env) => resolve(env.MARKET_DESK_HOME || join(homedir(), '.market-desk'));

/** Legacy journal locations, checked before a new default journal is created. */
export const legacyStores = root => [join(root, 'runtime', STORE_FILE)].filter(p => existsSync(p));

/**
 * The journal path: --store, then MARKET_DESK_STORE, then the per-user home. Creating a new default journal while a
 * legacy one exists throws LegacyStoreError, so history is never forked or hidden by a path change.
 */
export function resolveStorePath({ explicit = null, env = process.env, root }) {
  if (explicit) return resolve(explicit);
  if (env.MARKET_DESK_STORE) return resolve(env.MARKET_DESK_STORE);
  const home = deskHome(env);
  const path = join(home, STORE_FILE);
  if (existsSync(path)) return path;
  const legacy = legacyStores(root);
  if (legacy.length) {
    throw new LegacyStoreError(`a journal already exists at ${legacy[0]}, and the new default ${path} does not. `
      + `Move it with: ./desk migrate-store   (stop the collector first). To keep using it as is, pass --store ${legacy[0]}.`);
  }
  mkdirSync(home, { recursive: true, mode: 0o700 });
  return path;
}

function tableCounts(db) {
  const tables = db.prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name").all().map(r => r.name);
  return Object.fromEntries(tables.map(t => [t, Number(db.prepare(`SELECT count(*) AS n FROM "${t.replace(/"/g, '""')}"`).get().n)]));
}

function integrity(path) {
  const db = new DatabaseSync(path, { readOnly: true });
  try { return { ok: db.prepare('PRAGMA integrity_check').get().integrity_check === 'ok', counts: tableCounts(db) }; }
  finally { db.close(); }
}

/** Processes other than this one holding the file open (lsof). Unknown when lsof is unavailable. */
export function openHolders(path, { lsof = spawnSync } = {}) {
  const result = lsof('lsof', ['-t', path, `${path}-wal`], { encoding: 'utf8' });
  if (result.error) return null;
  return [...new Set((result.stdout || '').split('\n').map(s => Number(s.trim())).filter(pid => pid && pid !== process.pid))];
}

/**
 * Moves a legacy journal into the per-user home. Refuses while any process holds the source open, or when the target
 * exists. Copies with VACUUM INTO, checks integrity and every table's row count, and renames the source
 * `<name>.migrated-<stamp>` instead of deleting it.
 */
export function migrateStore({ from, to, now = () => Date.now() / 1000, holders = openHolders }) {
  if (!existsSync(from)) throw new Error(`no journal at ${from}`);
  if (existsSync(to)) throw new Error(`${to} already exists; refusing to replace it`);
  const busy = holders(from);
  if (busy === null) throw new Error('cannot check whether the journal is in use (lsof is unavailable); not migrating');
  if (busy.length) throw new Error(`the journal is open in process ${busy.join(', ')}; stop the collector (Ctrl-C in its tab) and retry`);
  const before = integrity(from);
  if (!before.ok) throw new Error(`${from} fails PRAGMA integrity_check; not migrating`);
  mkdirSync(dirname(to), { recursive: true, mode: 0o700 });
  const source = new DatabaseSync(from);
  try { source.exec(`VACUUM INTO '${to.replace(/'/g, "''")}'`); } finally { source.close(); }
  chmodSync(to, 0o600);
  const after = integrity(to);
  const mismatched = Object.keys({ ...before.counts, ...after.counts }).filter(t => before.counts[t] !== after.counts[t]);
  if (!after.ok || mismatched.length) {
    unlinkSync(to);
    throw new Error(`the copy did not verify (${after.ok ? `row counts differ: ${mismatched.join(', ')}` : 'integrity_check failed'}); the source is untouched`);
  }
  const stamp = new Date(now() * 1000).toISOString().replace(/[-:]/g, '').replace(/\.\d+Z$/, 'Z');
  const kept = `${from}.migrated-${stamp}`;
  renameSync(from, kept);
  for (const suffix of ['-wal', '-shm']) if (existsSync(`${from}${suffix}`)) renameSync(`${from}${suffix}`, `${kept}${suffix}`);
  const dest = new DatabaseSync(to);
  try {
    dest.prepare('CREATE TABLE IF NOT EXISTS state (key TEXT PRIMARY KEY, value TEXT NOT NULL)').run();
    dest.prepare('INSERT INTO state (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value')
      .run('desk_store_provenance', JSON.stringify({ migrated_from: from, kept_as: kept, at: now(), counts: before.counts }));
  } finally { dest.close(); }
  return { from, to, kept_as: kept, counts: before.counts };
}

/**
 * Writes a verified snapshot of the open journal to <home>/backups (and to MARKET_DESK_BACKUP_DIR when that directory
 * exists, e.g. an external drive). Keeps the newest `keep` snapshots in each place; only files named by this function
 * are ever pruned.
 */
export function backupStore(store, { home, env = process.env, now = () => Date.now() / 1000, keep = DEFAULT_KEEP_BACKUPS }) {
  const stamp = new Date(now() * 1000).toISOString().replace(/[-:]/g, '').replace(/\.\d+Z$/, 'Z');
  const dir = join(home, 'backups');
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  const path = join(dir, `harness-${stamp}.sqlite`);
  if (existsSync(path)) throw new Error(`${path} already exists`);
  store.db.exec(`VACUUM INTO '${path.replace(/'/g, "''")}'`);
  chmodSync(path, 0o600);
  const check = integrity(path);
  if (!check.ok) { unlinkSync(path); throw new Error('the snapshot failed integrity_check and was removed'); }
  const copies = [path];
  let external = null;
  if (env.MARKET_DESK_BACKUP_DIR) {
    if (existsSync(env.MARKET_DESK_BACKUP_DIR) && statSync(env.MARKET_DESK_BACKUP_DIR).isDirectory()) {
      const target = join(env.MARKET_DESK_BACKUP_DIR, `harness-${stamp}.sqlite`);
      copyFileSync(path, target);
      copies.push(target);
      external = { dir: env.MARKET_DESK_BACKUP_DIR, written: target };
    } else external = { dir: env.MARKET_DESK_BACKUP_DIR, skipped: 'not mounted or not a directory' };
  }
  const pruned = [];
  for (const where of [dir, external?.written ? env.MARKET_DESK_BACKUP_DIR : null].filter(Boolean)) {
    const snaps = readdirSync(where).filter(n => BACKUP_NAME.test(n)).sort();
    for (const old of snaps.slice(0, Math.max(0, snaps.length - keep))) { unlinkSync(join(where, old)); pruned.push(join(where, old)); }
  }
  store.setState('desk_last_backup_at', now());
  return { path, copies, external, rows: check.counts, pruned };
}
