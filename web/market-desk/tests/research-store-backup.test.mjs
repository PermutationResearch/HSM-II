// Research backups must restore: copied consistently, checked, and read back
// through the desk's own code. Temp homes only.
import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { backupResearch, verifyResearchBackup, researchFiles } from '../research/research-backup.mjs';
import { createEvidenceStore } from '../../research/core/evidence-store.mjs';
import { createResearchJobs } from '../research-jobs.mjs';

function deskHome(t) {
  const home = mkdtempSync(join(tmpdir(), 'research-backup-'));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const jobs = createResearchJobs({ dbPath: join(home, 'research.sqlite'), storePath: join(home, 'harness.sqlite') });
  jobs.recordMonitor('trenches', 'ok', { status: 'ok' }, null, 1794105000);
  jobs.close();
  const harness = new DatabaseSync(join(home, 'harness.sqlite'));
  harness.exec("PRAGMA journal_mode=WAL; CREATE TABLE observations (id INTEGER PRIMARY KEY, kind TEXT, observed_at REAL); INSERT INTO observations(kind,observed_at) VALUES('quote',1),('pool',2)");
  harness.close();
  mkdirSync(join(home, 'research-chats'));
  const chat = new DatabaseSync(join(home, 'research-chats', '0b9e7a8c-4f3e-4d2a-9c1b-2e5f6a7b8c9d.sqlite'));
  chat.exec('CREATE TABLE notes (id INTEGER PRIMARY KEY, text TEXT); INSERT INTO notes(text) VALUES (\'hello\')');
  chat.close();
  writeFileSync(join(home, 'ironflow-hip4-research-dataset.json'), '{"rows":[]}');
  writeFileSync(join(home, 'hearth-mcp.token'), 'secret-token-that-must-not-be-copied-0123456789');
  return home;
}

let clock = Date.UTC(2026, 10, 8, 3, 0, 0);
const tick = () => (clock += 1000);

test('a backup copies every store and dataset, with hashes and row counts, and no secrets', async t => {
  const home = deskHome(t);
  const result = backupResearch({ home, now: tick, minFreeBytes: 0 });
  assert.equal(result.status, 'ok');
  const names = readdirSync(result.dir);
  assert.ok(names.includes('manifest.json') && names.includes('research.sqlite') && names.includes('harness.sqlite'));
  assert.ok(!names.includes('hearth-mcp.token'), 'tokens are never copied');
  assert.deepEqual(researchFiles(home).map(([path]) => path).sort(), ['harness.sqlite', 'ironflow-hip4-research-dataset.json', 'research-chats/0b9e7a8c-4f3e-4d2a-9c1b-2e5f6a7b8c9d.sqlite', 'research.sqlite']);
});

test('verify restores into a throwaway home and reads it back through the desk code', async t => {
  const home = deskHome(t);
  const { dir } = backupResearch({ home, now: tick, minFreeBytes: 0 });
  const verified = await verifyResearchBackup({ dir });
  assert.equal(verified.status, 'restored', JSON.stringify(verified.problems));
  assert.equal(verified.read_back.monitor_products, 1, 'the monitor row came back through createResearchJobs');
  assert.equal(verified.files, 4);
});

test('a changed or missing backup file fails verification', async t => {
  const home = deskHome(t);
  const { dir } = backupResearch({ home, now: tick, minFreeBytes: 0 });
  const db = new DatabaseSync(join(dir, 'harness.sqlite'));
  db.exec("INSERT INTO observations(kind,observed_at) VALUES('quote',3)");
  db.close();
  const changed = await verifyResearchBackup({ dir });
  assert.equal(changed.status, 'failed');
  assert.match(changed.problems.join(), /harness\.sqlite: sha256 differs/);
  rmSync(join(dir, 'research.sqlite'));
  assert.match((await verifyResearchBackup({ dir })).problems.join(), /research\.sqlite: missing/);
});

test('a backup is skipped when the disk is low, and only its own folders are pruned', async t => {
  const home = deskHome(t);
  assert.equal(backupResearch({ home, now: tick, freeBytes: () => 1024, minFreeBytes: 3 * 1024 ** 3 }).status, 'skipped_low_disk');
  mkdirSync(join(home, 'research-backups', 'snapshot-2026-11-06-audit-repair'), { recursive: true });
  const made = [];
  for (let i = 0; i < 4; i++) made.push(backupResearch({ home, now: () => (clock += 60_000), keep: 2, minFreeBytes: 0 }).dir);
  const left = readdirSync(join(home, 'research-backups')).sort();
  assert.equal(left.filter(n => n.startsWith('research-')).length, 2);
  assert.ok(left.includes('snapshot-2026-11-06-audit-repair'), 'a folder this code did not name is never pruned');
  assert.ok(!existsSync(made[0]) && existsSync(made[3]));
});

test('the monitor backs up once a day, proves the restore, and records it', async t => {
  const home = deskHome(t);
  const { runScheduledReview } = await import('../research/workspace-monitor.mjs');
  const recorded = [];
  const jobs = { recordMonitor: (product, status, report, error) => recorded.push({ product, status, report, error }), monitorStatus: () => [] };
  const quiet = { collectThelma: async () => ({ status: 'skipped' }), reviewProducts: async () => ({ products: [] }), collectBooks: async () => ({ status: 'skipped' }), reviewRules: async () => ({ status: 'skipped' }), reviewShadow: async () => ({ status: 'skipped' }) };
  const day = 1794105000;
  const first = await runScheduledReview(jobs, { home }, { now: day, ...quiet });
  const backup = recorded.find(r => r.product === 'research_backup');
  assert.equal(backup.status, 'ok', JSON.stringify(backup));
  assert.equal(backup.report.verified.status, 'restored');
  assert.ok(first.products.some(p => p.product === 'research_backup' && p.status === 'ok'));
  recorded.length = 0;
  await runScheduledReview(jobs, { home }, { now: day + 3600, ...quiet });
  assert.equal(recorded.find(r => r.product === 'research_backup').status, 'recent', 'not again within a day');
  recorded.length = 0;
  await runScheduledReview(jobs, { home }, { now: day + 90000, ...quiet });
  assert.equal(recorded.find(r => r.product === 'research_backup').status, 'ok', 'again after a day');
});

test('backup and restore retain spilled evidence and session taint',async t=>{const home=deskHome(t),store=createEvidenceStore({home,maxBytes:8});const payload={rows:['é'.repeat(40)]},id=store.put({tool:'feed',payload,threadId:'thread'});store.close();const {dir}=backupResearch({home,now:tick,minFreeBytes:0});const result=await verifyResearchBackup({dir,readBack:restored=>{const reopened=createEvidenceStore({home:restored});try{assert.deepEqual(reopened.get(id).payload,payload);assert.equal(reopened.isThreadTainted('thread'),true);return {ok:true}}finally{reopened.close()}}});assert.equal(result.status,'restored')});
