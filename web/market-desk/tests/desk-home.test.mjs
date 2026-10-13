import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { openHarnessStore } from '../harness-store.mjs';
import { resolveStorePath, migrateStore, backupStore, openHolders, LegacyStoreError, STORE_FILE } from '../desk-home.mjs';
import { runDesk } from '../desk.mjs';

const T0 = 1_800_000_000;
const dir = mkdtempSync(join(tmpdir(), 'desk-home-'));
const mode = path => statSync(path).mode & 0o777;
/** A small journal with rows in a few tables, like a real one. */
function journal(path, quotes = 3) {
  mkdirSync(join(path, '..'), { recursive: true });
  const store = openHarnessStore(path);
  store.record(Array.from({ length: quotes }, (_, i) => ({ source: 'rh', kind: 'quote', key: 'NVDA', observed_at: T0 + i, fetched_at: T0 + i, max_age_s: 120, value: { mid: 100 + i } })));
  store.decide({ at: T0, signal: 'x', key: 'NVDA', action: 'buy', status: 'approved' });
  store.setState('council_eligibility', { jurisdiction: 'CA', status: 'confirmed' });
  store.close();
  return path;
}
const count = (path, table) => { const db = new DatabaseSync(path, { readOnly: true }); try { return db.prepare(`SELECT count(*) n FROM ${table}`).get().n; } finally { db.close(); } };

try {
  // Resolution: --store, then MARKET_DESK_STORE, then the per-user home (created private).
  {
    const root = join(dir, 'pkg-clean');
    mkdirSync(root);
    assert.equal(resolveStorePath({ explicit: join(dir, 'x.sqlite'), env: {}, root }), join(dir, 'x.sqlite'));
    assert.equal(resolveStorePath({ env: { MARKET_DESK_STORE: join(dir, 'y.sqlite') }, root }), join(dir, 'y.sqlite'));
    const home = join(dir, 'home-a');
    assert.equal(resolveStorePath({ env: { MARKET_DESK_HOME: home }, root }), join(home, STORE_FILE));
    assert.equal(mode(home), 0o700, 'the home is private');
  }

  // A path change never forks history: a legacy journal blocks a new empty default until it is migrated.
  {
    const root = join(dir, 'pkg-legacy');
    journal(join(root, 'runtime', STORE_FILE));
    const home = join(dir, 'home-b');
    assert.throws(() => resolveStorePath({ env: { MARKET_DESK_HOME: home }, root }),
      e => e instanceof LegacyStoreError && /migrate-store/.test(e.message) && e.message.includes(join(root, 'runtime', STORE_FILE)));
    assert.equal(existsSync(join(home, STORE_FILE)), false, 'no empty journal was created');
    journal(join(home, STORE_FILE));
    assert.equal(resolveStorePath({ env: { MARKET_DESK_HOME: home }, root }), join(home, STORE_FILE), 'once the home has a journal, it wins');
  }

  // Migration: refuses while the file is open or the target exists; otherwise copies, verifies and keeps the original.
  {
    const from = journal(join(dir, 'legacy-1', STORE_FILE), 5);
    const to = join(dir, 'home-c', STORE_FILE);
    assert.throws(() => migrateStore({ from, to, holders: () => [4242] }), /open in process 4242; stop the collector/);
    assert.throws(() => migrateStore({ from, to, holders: () => null }), /lsof is unavailable/);
    assert.equal(existsSync(from), true, 'a refused migration leaves the source in place');
    const r = migrateStore({ from, to, now: () => T0, holders: () => [] });
    assert.equal(count(to, 'observations'), 5);
    assert.equal(count(to, 'decisions'), 1);
    assert.equal(mode(to), 0o600);
    assert.equal(existsSync(from), false);
    assert.equal(r.kept_as, `${from}.migrated-20270115T080000Z`);
    assert.equal(count(r.kept_as, 'observations'), 5, 'the original is kept, renamed, not deleted');
    const store = openHarnessStore(to);
    assert.equal(store.getState('desk_store_provenance').migrated_from, from, 'the journal records where it came from');
    assert.deepEqual(store.getState('council_eligibility'), { jurisdiction: 'CA', status: 'confirmed' }, 'state travels');
    store.close();
    const again = journal(join(dir, 'legacy-2', STORE_FILE));
    assert.throws(() => migrateStore({ from: again, to, holders: () => [] }), /already exists; refusing to replace it/);
  }

  // lsof sees this process's own handle but never reports it as a blocker.
  {
    const path = journal(join(dir, 'lsof', STORE_FILE));
    const store = openHarnessStore(path);
    const holders = openHolders(path);
    assert.ok(holders === null || !holders.includes(process.pid));
    store.close();
  }

  // Backups: verified, private, pruned to `keep`, never touching files they did not write; external copy when mounted.
  {
    const home = join(dir, 'home-d');
    const store = openHarnessStore(journal(join(home, STORE_FILE)));
    mkdirSync(join(home, 'backups'), { recursive: true });
    writeFileSync(join(home, 'backups', 'notes.txt'), 'mine');
    const missing = backupStore(store, { home, env: { MARKET_DESK_BACKUP_DIR: join(dir, 'not-mounted') }, now: () => T0, keep: 2 });
    assert.equal(missing.external.skipped, 'not mounted or not a directory');
    assert.equal(mode(missing.path), 0o600);
    assert.equal(count(missing.path, 'observations'), 3);
    const ext = join(dir, 'lacie');
    mkdirSync(ext);
    for (const t of [T0 + 1, T0 + 2, T0 + 3]) backupStore(store, { home, env: { MARKET_DESK_BACKUP_DIR: ext }, now: () => t, keep: 2 });
    assert.deepEqual(readdirSync(join(home, 'backups')).sort(),
      ['harness-20270115T080002Z.sqlite', 'harness-20270115T080003Z.sqlite', 'notes.txt'], 'newest two kept; other files untouched');
    assert.deepEqual(readdirSync(ext).sort(), ['harness-20270115T080002Z.sqlite', 'harness-20270115T080003Z.sqlite']);
    assert.equal(store.getState('desk_last_backup_at'), T0 + 3);
    store.close();
  }

  // ./desk takes one verified snapshot a day on its own.
  {
    const home = join(dir, 'home-e');
    const store = openHarnessStore(journal(join(home, STORE_FILE)));
    const lines = [];
    let clock = T0;
    const opts = { store, now: () => clock, print: l => lines.push(String(l)), env: {}, home, storePath: join(home, STORE_FILE) };
    await runDesk([], opts);
    clock = T0 + 3600;
    await runDesk([], opts);
    assert.equal(readdirSync(join(home, 'backups')).length, 1, 'one snapshot for the day');
    assert.equal(lines.filter(l => l.startsWith('Backup: ')).length, 1);
    clock = T0 + 21 * 3600;
    await runDesk([], opts);
    assert.equal(readdirSync(join(home, 'backups')).length, 2, 'and another the next day');
    const where = await runDesk(['where'], opts);
    assert.equal(where.journal, join(home, STORE_FILE));
    store.close();
  }

  // The real entry point: migrate-store from an explicit path, then where.
  {
    const script = fileURLToPath(new URL('../desk', import.meta.url));
    const from = journal(join(dir, 'legacy-cli', STORE_FILE), 4);
    const home = join(dir, 'home-cli');
    const env = { ...process.env, MARKET_DESK_HOME: home, MARKET_DESK_STORE: '' };
    const moved = spawnSync(script, ['migrate-store', '--from', from], { encoding: 'utf8', env });
    assert.equal(moved.status, 0, moved.stderr);
    assert.match(moved.stdout, /verified: .*observations 4/);
    const where = spawnSync(script, ['where'], { encoding: 'utf8', env });
    assert.equal(where.status, 0, where.stderr);
    assert.match(where.stdout, new RegExp(`journal: ${join(home, STORE_FILE).replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}`));
    assert.match(where.stdout, /provenance: .*migrated_from/);
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}
console.log('desk home tests passed');
