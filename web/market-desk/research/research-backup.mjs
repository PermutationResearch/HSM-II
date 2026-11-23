// Backup AND restore for the research stores in a desk home.
//
//   node research/research-backup.mjs backup          one dated folder in $MARKET_DESK_HOME/research-backups
//   node research/research-backup.mjs verify <folder> prove it restores
//
// backup: every SQLite store is copied with VACUUM INTO (a consistent copy of
// a live database, WAL included) and checked with integrity_check; research
// datasets (JSON) are copied as files. A manifest records each file's SHA-256,
// size and per-table row counts. It is skipped when the disk is low, and keeps
// `keep` daily and four older weekly snapshots after a successful restore. Only named snapshots are pruned.
//
// verify: re-hashes every file, re-runs integrity_check, compares row counts,
// then restores into a throwaway home and reads it back through the desk's own
// code (research jobs, chat memory, run store). A backup that has never been
// restored is a hope, not a backup.
//
// Secrets are not copied (hearth-mcp.token, keys). Nothing here writes to the
// live stores: VACUUM INTO only reads them.

import { createHash } from 'node:crypto';
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statfsSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { DatabaseSync } from 'node:sqlite';
import {chatFiles,checkBackupReferences} from './research-backup-references.mjs';
import {createEvidenceStore} from '../../research/core/evidence-store.mjs';
import {durableWrite,syncPath} from '../../research/core/durable-file.mjs';
import {backupRetention} from './research-backup-retention.mjs';
import {alertStorage} from './research-storage-alerts.mjs';

export const BACKUP_DIR = 'research-backups';
export const FOLDER_NAME = /^research-\d{8}T\d{6}Z$/;
// Distinct from research/backup.mjs (research-backup/v1), an ad hoc snapshot that also takes the
// Pinechart database and THELMA ledger but has no restore drill.
export const MANIFEST_SCHEMA = 'research-home-backup/v1';
const MIN_FREE_BYTES = 3 * 1024 ** 3;
// evidence.sqlite holds the results chat threads refer to by evidence_id (2026-11-10), so a backup carries both.
const INVENTORY_SCOPE = 'desk-state/v2';
const VERIFICATION_SCOPE = 'rehydrated-chat-and-nested-evidence/v1';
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
  const files = readdirSync(home).filter(name=>name.endsWith('.sqlite')&&!['evidence.sqlite','async-tasks.sqlite'].includes(name)).sort().map(name=>[name,'sqlite']);
  files.push(...chatFiles(home).map(path=>[path,'sqlite']));
  for(const path of ['research-chats/thread-meta.json','desk-state.json','research-storage-policy.json','research-artifact-archives.json','research-storage-alerts.json'])if(existsSync(join(home,path)))files.push([path,'json']);
  for (const name of readdirSync(home).filter(n => DATASETS.test(n)).sort()) files.push([name, 'json']);
  // Child sessions refer to tasks, which in turn refer to evidence. Copy receipts after their dependants.
  if(existsSync(join(home,'async-tasks.sqlite')))files.push(['async-tasks.sqlite','sqlite']);
  // A tool commits evidence before writing a reference in a dependent store. Snapshot evidence last so a live
  // commit during this backup cannot put a newer chat/task reference ahead of its copied evidence.
  if(existsSync(join(home,'evidence.sqlite')))files.push(['evidence.sqlite','sqlite']);
  return files;
}

export function backupResearch({ home, backupRoot = join(home, BACKUP_DIR), now = () => Date.now(), keep = 7, weekly = 4, minFreeBytes = MIN_FREE_BYTES, freeBytes = dir => { const s = statfsSync(dir); return s.bavail * s.bsize; } }) {
  if(!Number.isInteger(weekly)||weekly<0)throw Error('weekly must be nonnegative');
  if(!Number.isInteger(keep)||keep<1)throw Error('keep must retain at least one backup');
  // An explicitly selected external destination avoids staging another full copy on a nearly full source disk.
  // The caller verifies the mounted volume; the same reserve, inventory and restore checks still apply.
  const root = backupRoot;
  mkdirSync(root, { recursive: true, mode: 0o700 });
  const free = freeBytes(root);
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
      if(freeBytes(root)<minFreeBytes+statSync(source).size+8*1024**2)throw new Error('Not enough free space to complete the research backup');
      mkdirSync(dirname(target),{recursive:true,mode:0o700});
      if (kind === 'sqlite') {
        const db = new DatabaseSync(source, { readOnly: true });
        try { db.exec(`VACUUM INTO ${quote(target)}`); } finally { db.close(); }
        if (!integrityOk(target)) throw new Error(`${relative} failed integrity_check after backup`);
        if(relative==='evidence.sqlite'){const snapshot=new DatabaseSync(target,{readOnly:true});try{if(snapshot.prepare("SELECT 1 FROM sqlite_master WHERE type='table' AND name='evidence_spills'").get())for(const {id} of snapshot.prepare('SELECT id FROM evidence_spills').all()){if(!/^ev_[0-9a-f]{16}$/.test(id))throw new Error('Invalid evidence spill id in snapshot');const blob=join('evidence-blobs',`${id}.json`);if(!known.has(blob)){known.add(blob);pending.push([blob,'blob']);}}}finally{snapshot.close();}}
      } else copyFileSync(source, target);
      chmodSync(target, 0o600);syncPath(target);syncPath(dirname(target));
      files.push({ path: relative, kind, bytes: statSync(target).size, sha256: sha256File(target), ...(kind === 'sqlite' ? { rows: tableCounts(target) } : {}) });
    }
  } catch (error) {
    rmSync(dir, { recursive: true, force: true });
    throw error;
  }
  const manifest = { schema: MANIFEST_SCHEMA, inventory_scope:INVENTORY_SCOPE, consistency:'per-store SQLite snapshots; evidence captured after dependent stores; references verified on restore', created_at: new Date(now()).toISOString(), home, files };
  durableWrite(join(dir,'manifest.json'),JSON.stringify(manifest,null,1)+'\n');syncPath(root);
  return { status: 'ok', dir, files: files.length, bytes: files.reduce((sum, f) => sum + f.bytes, 0), pruned:[], keep, weekly };
}

/**
 * Prove a backup restores. `readBack(restoredHome)` reads the restored home
 * through application code and returns a summary; it defaults to the desk's.
 */
export async function verifyResearchBackup({ dir, readBack = defaultReadBack }) {
  // A failed recheck must invalidate the earlier successful proof.
  rmSync(join(dir,'restore-verified.json'),{force:true});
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
    const references=checkBackupReferences(restored);
    if(references.problems.length)return {status:'failed',dir,problems:references.problems};
    const read = await readBack(restored);
    durableWrite(join(dir,'restore-verified.json'),JSON.stringify({verification_scope:VERIFICATION_SCOPE,manifest_sha256:sha256File(join(dir,'manifest.json')),verified_at:new Date().toISOString()},null,1)+'\n');
    return { status: 'restored', dir, files: manifest.files.length, references, read_back: read };
  } catch (error) {
    return { status: 'failed', dir, problems: [`read back: ${error.message}`] };
  } finally {
    rmSync(restored, { recursive: true, force: true });
  }
}

// Only an application-verified backup may authorize calendar retention. Creating a folder alone
// never prunes a good older copy. The live home is not modified by verification.
function finishVerifiedBackup(home,made,verified){
 if(verified.status!=='restored')return [];
 const root=join(home,BACKUP_DIR),backups=readdirSync(root).filter(name=>FOLDER_NAME.test(name)).map(name=>({name,at:latestBackupTime(name),verified:verifiedInventory(join(root,name))}));
 const plan=backupRetention(backups,{daily:made.keep??7,weekly:made.weekly??4});
 durableWrite(join(home,'research-backup-retention.json'),JSON.stringify({...plan,planned_at:new Date().toISOString()},null,1)+'\n');
 for(const name of plan.prune)rmSync(join(root,name),{recursive:true,force:true});syncPath(root);return plan.prune;
}
function currentInventory(dir){try{return JSON.parse(readFileSync(join(dir,'manifest.json'),'utf8')).inventory_scope===INVENTORY_SCOPE}catch{return false}}
export function verifiedInventory(dir){try{const proof=JSON.parse(readFileSync(join(dir,'restore-verified.json'),'utf8'));return currentInventory(dir)&&proof.verification_scope===VERIFICATION_SCOPE&&proof.manifest_sha256===sha256File(join(dir,'manifest.json'))}catch{return false}}

function latestBackupTime(name){const s=name.slice('research-'.length);return Date.UTC(+s.slice(0,4),+s.slice(4,6)-1,+s.slice(6,8),+s.slice(9,11),+s.slice(11,13),+s.slice(13,15))}

/** The newest backup folder this module made, with its time in seconds, or null. */
export function latestBackup(home) {
  const root = join(home, BACKUP_DIR);
  if (!existsSync(root)) return null;
  const name = readdirSync(root).filter(n => FOLDER_NAME.test(n)).sort().at(-1);
  if (!name) return null;
  const at = latestBackupTime(name)/1000;
  return { dir: join(root, name), at };
}

/**
 * The monitor's daily stage: when the newest backup is older than a day, back
 * up and prove the restore, then record product 'research_backup'. Cheap
 * otherwise (one directory listing).
 */
async function runDailyResearchBackup(jobs, paths, now = Math.floor(Date.now() / 1000), { maxAgeSeconds = 86400, backup = backupResearch, verify = verifyResearchBackup } = {}) {
  const record = (status, report, error = null) => { jobs.recordMonitor('research_backup', status, report, error, now);if(paths.home&&!process.env.NODE_TEST_CONTEXT)alertStorage(paths.home,{product:'research_backup',status,verifiedAt:latestBackup(paths.home)?.at});return { status }; };
  if (!paths.home) return record('not_configured', null, 'Desk home is not configured');
  const latest = latestBackup(paths.home);
  if (latest && now - latest.at < maxAgeSeconds && verifiedInventory(latest.dir)) return record('recent', { dir: latest.dir, age_seconds: Math.round(now - latest.at) });
  // Resume verification of an already-created current-scope snapshot after a process interruption, instead of
  // making another large copy every five minutes when verification fails. Older inventory scopes are upgraded.
  if(latest&&now-latest.at<maxAgeSeconds&&currentInventory(latest.dir)){const verified=await verify({dir:latest.dir}),made={dir:latest.dir,keep:7};const pruned=finishVerifiedBackup(paths.home,made,verified);return record(verified.status==='restored'?'ok':'restore_failed',{...made,verified,pruned})}
  const made = backup({ home: paths.home, now: () => now * 1000 });
  if (made.status !== 'ok') return record(made.status, made);
  const verified = await verify({ dir: made.dir });
  made.pruned=finishVerifiedBackup(paths.home,made,verified);
  return record(verified.status === 'restored' ? 'ok' : 'restore_failed', { ...made, verified });
}

export async function dailyResearchBackup(jobs,paths,now=Math.floor(Date.now()/1000),options={}){try{return await runDailyResearchBackup(jobs,paths,now,options)}catch(error){jobs.recordMonitor('research_backup','error',null,String(error.message).slice(0,500),now);if(paths.home&&!process.env.NODE_TEST_CONTEXT)alertStorage(paths.home,{product:'research_backup',status:'error'});return {status:'error'}}}

async function defaultReadBack(home) {
  const summary = {};
  if (existsSync(join(home, 'research.sqlite'))) {
    const { createResearchJobs } = await import('../research-jobs.mjs');
    const jobs = createResearchJobs({ dbPath: join(home, 'research.sqlite'), storePath: join(home, 'harness.sqlite') });
    try { summary.comparisons = jobs.listComparisons().length; summary.monitor_products = jobs.monitorStatus().length; } finally { await jobs.close?.(); }
  }
  if (existsSync(join(home, 'research-chats'))) {
    const { createChatMemory } = await import(process.env.RESEARCH_BACKUP_CHAT_MEMORY||'./chat-memory.mjs');
    const evidence=existsSync(join(home,'evidence.sqlite'))?createEvidenceStore({home}):null;
    const memory = createChatMemory({ home, evidence, modelCall: async () => ({ content: '' }), reopenRun: () => ({ events: [] }) });
    try { const listed=memory.list({activeIds:new Set()});if(listed.errors.length)throw Error(`${listed.errors.length} restored chats could not be read`);summary.chats=listed.threads.length; } finally { memory.close?.();evidence?.close(); }
  }
  if (existsSync(join(home, 'research-runs.sqlite'))) {
    const { openRunStore } = await import('../../research/core/research-run-store.mjs');
    const store = openRunStore({ home });
    const db=new DatabaseSync(join(home,'research-runs.sqlite'),{readOnly:true});
    try { const rows=db.prepare('SELECT id FROM research_runs').all();for(const row of rows)store.readRun(row.id);summary.runs=rows.length; } finally { db.close();store.close(); }
  }
  return summary;
}

async function main() {
  const { deskHome } = await import('../desk-home.mjs');
  const [command, folder] = process.argv.slice(2);
  const home = deskHome();
  if (command === 'backup') {const made=backupResearch({home});if(made.status==='ok'){const verified=await verifyResearchBackup({dir:made.dir});made.verified=verified;made.pruned=finishVerifiedBackup(home,made,verified);if(verified.status!=='restored')process.exitCode=1}console.log(JSON.stringify(made,null,1));}
  else if (command === 'verify' && folder) {const result=await verifyResearchBackup({dir:folder});console.log(JSON.stringify(result,null,1));if(result.status!=='restored')process.exitCode=1;}
  else { console.error('usage: research-backup.mjs backup | verify <folder>'); process.exitCode = 2; }
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) await main();
