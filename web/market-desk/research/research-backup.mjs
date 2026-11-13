// Backup AND restore for the research stores in a desk home.
//
//   node research/research-backup.mjs backup          one dated folder in $MARKET_DESK_HOME/research-backups
//   node research/research-backup.mjs verify <folder> prove it restores
//
// backup: every SQLite store is copied with VACUUM INTO (a consistent copy of
// a live database, WAL included) and checked with integrity_check; research
// datasets (JSON) are copied as files. A manifest records each file's SHA-256,
// size and per-table row counts. It is skipped when the disk is low, and keeps
// the newest `keep` folders, pruning only folders this module named.
//
// verify: re-hashes every file, re-runs integrity_check, compares row counts,
// then restores into a throwaway home and reads it back through the desk's own
// code (research jobs, chat memory, run store). A backup that has never been
// restored is a hope, not a backup.
//
// Secrets are not copied (hearth-mcp.token, keys). Nothing here writes to the
// live stores: VACUUM INTO only reads them.

import { createHash } from 'node:crypto';
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statfsSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { DatabaseSync } from 'node:sqlite';

export const BACKUP_DIR = 'research-backups';
export const FOLDER_NAME = /^research-\d{8}T\d{6}Z$/;
// Distinct from research/backup.mjs (research-backup/v1), an ad hoc snapshot that also takes the
// Pinechart database and THELMA ledger but has no restore drill.
export const MANIFEST_SCHEMA = 'research-home-backup/v1';
const MIN_FREE_BYTES = 3 * 1024 ** 3;
// evidence.sqlite holds the results chat threads refer to by evidence_id (2026-11-10), so a backup carries both.
const STORES = ['research.sqlite', 'research-observations.sqlite', 'research-runs.sqlite', 'harness.sqlite', 'evidence.sqlite'];
const DATASETS = /^(?:ironflow-hip4-[\w.-]+|pinechart-research-study|thelma-outcomes)\.json$/;

const sha256File = path => createHash('sha256').update(readFileSync(path)).digest('hex');
const quote = path => `'${path.replace(/'/g, "''")}'`;

function tableCounts(path) {
  const db = new DatabaseSync(path, { readOnly: true });
  try {
    const tables = db.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name").all().map(row => row.name);
    return Object.fromEntries(tables.map(name => [name, db.prepare(`SELECT count(*) AS n FROM "${name.replace(/"/g, '""')}"`).get().n]));
  } finally { db.close(); }
}

function integrityOk(path) {
  const db = new DatabaseSync(path, { readOnly: true });
  try { return db.prepare('PRAGMA integrity_check').all().every(row => Object.values(row)[0] === 'ok'); } finally { db.close(); }
}

/** The SQLite stores and datasets of a desk home, as [relative path, kind]. */
export function researchFiles(home) {
  const files = STORES.filter(name => existsSync(join(home, name))).map(name => [name, 'sqlite']);
  const chats = join(home, 'research-chats');
  if (existsSync(chats)) for (const name of readdirSync(chats).filter(n => /\.sqlite$/.test(n)).sort()) files.push([join('research-chats', name), 'sqlite']);
  for (const name of readdirSync(home).filter(n => DATASETS.test(n)).sort()) files.push([name, 'json']);
  return files;
}

export function backupResearch({ home, now = () => Date.now(), keep = 7, minFreeBytes = MIN_FREE_BYTES, freeBytes = dir => { const s = statfsSync(dir); return s.bavail * s.bsize; } }) {
  const root = join(home, BACKUP_DIR);
  mkdirSync(root, { recursive: true, mode: 0o700 });
  const free = freeBytes(home);
  if (free < minFreeBytes) return { status: 'skipped_low_disk', free_bytes: free, min_free_bytes: minFreeBytes };
  const stamp = new Date(now()).toISOString().replace(/[-:]/g, '').replace(/\.\d+Z$/, 'Z');
  const dir = join(root, `research-${stamp}`);
  if (existsSync(dir)) throw new Error(`${dir} already exists`);
  mkdirSync(join(dir, 'research-chats'), { recursive: true, mode: 0o700 });
  const files = [];
  try {
    const pending=researchFiles(home), known=new Set(pending.map(([relative])=>relative));
    for (const [relative, kind] of pending) {
      const source = join(home, relative), target = join(dir, relative);
      if(freeBytes(home)<minFreeBytes+statSync(source).size+8*1024**2)throw new Error('Not enough free space to complete the research backup');
      mkdirSync(dirname(target),{recursive:true,mode:0o700});
      if (kind === 'sqlite') {
        const db = new DatabaseSync(source, { readOnly: true });
        try { db.exec(`VACUUM INTO ${quote(target)}`); } finally { db.close(); }
        if (!integrityOk(target)) throw new Error(`${relative} failed integrity_check after backup`);
        if(relative==='evidence.sqlite'){const snapshot=new DatabaseSync(target,{readOnly:true});try{if(snapshot.prepare("SELECT 1 FROM sqlite_master WHERE type='table' AND name='evidence_spills'").get())for(const {id} of snapshot.prepare('SELECT id FROM evidence_spills').all()){if(!/^ev_[0-9a-f]{16}$/.test(id))throw new Error('Invalid evidence spill id in snapshot');const blob=join('evidence-blobs',`${id}.json`);if(!known.has(blob)){known.add(blob);pending.push([blob,'blob']);}}}finally{snapshot.close();}}
      } else copyFileSync(source, target);
      chmodSync(target, 0o600);
      files.push({ path: relative, kind, bytes: statSync(target).size, sha256: sha256File(target), ...(kind === 'sqlite' ? { rows: tableCounts(target) } : {}) });
    }
  } catch (error) {
    rmSync(dir, { recursive: true, force: true });
    throw error;
  }
  const manifest = { schema: MANIFEST_SCHEMA, created_at: new Date(now()).toISOString(), home, files };
  writeFileSync(join(dir, 'manifest.json'), JSON.stringify(manifest, null, 1) + '\n', { mode: 0o600 });
  const folders = readdirSync(root).filter(name => FOLDER_NAME.test(name)).sort();
  const pruned = folders.slice(0, Math.max(0, folders.length - keep));
  for (const name of pruned) rmSync(join(root, name), { recursive: true, force: true });
  return { status: 'ok', dir, files: files.length, bytes: files.reduce((sum, f) => sum + f.bytes, 0), pruned };
}

/**
 * Prove a backup restores. `readBack(restoredHome)` reads the restored home
 * through application code and returns a summary; it defaults to the desk's.
 */
export async function verifyResearchBackup({ dir, readBack = defaultReadBack }) {
  const manifest = JSON.parse(readFileSync(join(dir, 'manifest.json'), 'utf8'));
  if (manifest.schema !== MANIFEST_SCHEMA) throw new Error(`unknown manifest schema ${manifest.schema}`);
  const problems = [];
  for (const file of manifest.files) {
    const path = join(dir, file.path);
    if (!existsSync(path)) { problems.push(`${file.path}: missing`); continue; }
    if (sha256File(path) !== file.sha256) { problems.push(`${file.path}: sha256 differs`); continue; }
    if (file.kind === 'sqlite') {
      if (!integrityOk(path)) problems.push(`${file.path}: integrity_check failed`);
      else if (JSON.stringify(tableCounts(path)) !== JSON.stringify(file.rows)) problems.push(`${file.path}: row counts differ`);
    }
  }
  if (problems.length) return { status: 'failed', dir, problems };
  const restored = mkdtempSync(join(tmpdir(), 'research-restore-'));
  try {
    mkdirSync(join(restored, 'research-chats'), { recursive: true });
    for (const file of manifest.files) {mkdirSync(dirname(join(restored,file.path)),{recursive:true,mode:0o700});copyFileSync(join(dir, file.path), join(restored, file.path));}
    const read = await readBack(restored);
    return { status: 'restored', dir, files: manifest.files.length, read_back: read };
  } catch (error) {
    return { status: 'failed', dir, problems: [`read back: ${error.message}`] };
  } finally {
    rmSync(restored, { recursive: true, force: true });
  }
}

/** The newest backup folder this module made, with its time in seconds, or null. */
export function latestBackup(home) {
  const root = join(home, BACKUP_DIR);
  if (!existsSync(root)) return null;
  const name = readdirSync(root).filter(n => FOLDER_NAME.test(n)).sort().at(-1);
  if (!name) return null;
  const s = name.slice('research-'.length);
  const at = Date.UTC(+s.slice(0, 4), +s.slice(4, 6) - 1, +s.slice(6, 8), +s.slice(9, 11), +s.slice(11, 13), +s.slice(13, 15)) / 1000;
  return { dir: join(root, name), at };
}

/**
 * The monitor's daily stage: when the newest backup is older than a day, back
 * up and prove the restore, then record product 'research_backup'. Cheap
 * otherwise (one directory listing).
 */
export async function dailyResearchBackup(jobs, paths, now = Math.floor(Date.now() / 1000), { maxAgeSeconds = 86400, backup = backupResearch, verify = verifyResearchBackup } = {}) {
  const record = (status, report, error = null) => { jobs.recordMonitor('research_backup', status, report, error, now); return { status }; };
  if (!paths.home) return record('not_configured', null, 'Desk home is not configured');
  const latest = latestBackup(paths.home);
  if (latest && now - latest.at < maxAgeSeconds) return record('recent', { dir: latest.dir, age_seconds: Math.round(now - latest.at) });
  const made = backup({ home: paths.home, now: () => now * 1000 });
  if (made.status !== 'ok') return record(made.status, made);
  const verified = await verify({ dir: made.dir });
  return record(verified.status === 'restored' ? 'ok' : 'restore_failed', { ...made, verified });
}

async function defaultReadBack(home) {
  const summary = {};
  if (existsSync(join(home, 'research.sqlite'))) {
    const { createResearchJobs } = await import('../research-jobs.mjs');
    const jobs = createResearchJobs({ dbPath: join(home, 'research.sqlite'), storePath: join(home, 'harness.sqlite') });
    try { summary.comparisons = jobs.listComparisons().length; summary.monitor_products = jobs.monitorStatus().length; } finally { await jobs.close?.(); }
  }
  if (existsSync(join(home, 'research-chats'))) {
    const { createChatMemory } = await import('./chat-memory.mjs');
    const memory = createChatMemory({ home, modelCall: async () => ({ content: '' }), reopenRun: () => ({ events: [] }) });
    try { summary.chats = memory.list({ activeIds: new Set() }).threads?.length ?? 0; } finally { memory.close?.(); }
  }
  if (existsSync(join(home, 'research-runs.sqlite'))) {
    const { openRunStore } = await import('../../research/core/research-run-store.mjs');
    const store = openRunStore({ home });
    try { summary.runs = new DatabaseSync(join(home, 'research-runs.sqlite'), { readOnly: true }).prepare('SELECT count(*) AS n FROM research_runs').get().n; } finally { store.close(); }
  }
  return summary;
}

async function main() {
  const { deskHome } = await import('../desk-home.mjs');
  const [command, folder] = process.argv.slice(2);
  const home = deskHome();
  if (command === 'backup') console.log(JSON.stringify(backupResearch({ home }), null, 1));
  else if (command === 'verify' && folder) console.log(JSON.stringify(await verifyResearchBackup({ dir: folder }), null, 1));
  else { console.error('usage: research-backup.mjs backup | verify <folder>'); process.exitCode = 2; }
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) await main();
