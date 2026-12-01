import {createHash} from 'node:crypto';
// Research backups must restore: copied consistently, checked, and read back
// through the desk's own code. Temp homes only.
import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
const BACKUP_MODULE=process.env.RESEARCH_BACKUP_MODULE||new URL('../research/research-backup.mjs',import.meta.url).href;
const {backupResearch,verifyResearchBackup,researchFiles}=await import(BACKUP_MODULE);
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
  chat.exec("CREATE TABLE messages(i INTEGER PRIMARY KEY,kind TEXT,text TEXT); INSERT INTO messages VALUES(0,'user','Saved research'),(1,'talk','Recorded answer')");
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

test('an explicitly selected backup destination uses its reserve and restores without local staging', async t => {
  const home = deskHome(t), backupRoot = mkdtempSync(join(tmpdir(), 'external-research-backup-'));
  t.after(() => rmSync(backupRoot, {recursive: true, force: true}));
  const options = {home, backupRoot, now: tick, freeBytes: dir => dir === backupRoot ? 1e12 : 0};
  const made = backupResearch(options);
  assert.equal(made.status, 'ok');
  assert.ok(made.dir.startsWith(backupRoot + '/'));
  assert.equal(existsSync(join(home, 'research-backups')), false);
  assert.equal(JSON.parse(readFileSync(join(made.dir, 'manifest.json'))).home, home);
  assert.equal((await verifyResearchBackup({dir: made.dir})).status, 'restored');
  assert.equal(backupResearch({...options, freeBytes: () => 0}).status, 'skipped_low_disk');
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
  for (let i = 0; i < 4; i++) made.push(backupResearch({ home, now: () => (clock += 86400_000), keep: 2, weekly:0, minFreeBytes: 0 }).dir);
  for(const dir of made)assert.equal((await verifyResearchBackup({dir})).status,'restored');
  const left = readdirSync(join(home, 'research-backups')).sort();
  assert.equal(left.filter(n => n.startsWith('research-')).length, 4,'creating backups alone never prunes before restore');
  const {dailyResearchBackup}=await import(BACKUP_MODULE);
  await dailyResearchBackup({recordMonitor(){}},{home},Math.floor((clock+120000)/1000),{maxAgeSeconds:0,backup:options=>backupResearch({...options,keep:2,weekly:0,minFreeBytes:0})});
  assert.equal(readdirSync(join(home,'research-backups')).filter(n=>n.startsWith('research-')).length,2);
  assert.ok(left.includes('snapshot-2026-11-06-audit-repair'), 'a folder this code did not name is never pruned');
  assert.ok(!existsSync(made[0]));assert.equal(readdirSync(join(home,'research-backups')).filter(n=>n.startsWith('research-')).length,2);
});

test('the monitor backs up once a day, proves the restore, and records it', async t => {
  const home = deskHome(t);
  const { runScheduledReview } = await import(process.env.RESEARCH_MONITOR_MODULE||new URL('../research/workspace-monitor.mjs',import.meta.url).href);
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

test('backup inventory includes all desk SQLite stores, chat metadata and trash without copying tokens',async t=>{
 const home=deskHome(t);for(const name of ['jobs','async-tasks','watches','pins','ideas','research-cards','handoffs','episodes']){const db=new DatabaseSync(join(home,`${name}.sqlite`));db.exec('CREATE TABLE state(value TEXT); INSERT INTO state VALUES(\'retained\')');db.close()}
 writeFileSync(join(home,'research-chats','thread-meta.json'),'{"title":"Saved title"}');mkdirSync(join(home,'research-chats','trash'));const trash=new DatabaseSync(join(home,'research-chats','trash','deleted-123.sqlite'));trash.exec('CREATE TABLE messages(i INTEGER,kind TEXT,text TEXT);');trash.close();
 const paths=researchFiles(home).map(([path])=>path);for(const name of ['jobs','async-tasks','watches','pins','ideas','research-cards','handoffs','episodes'])assert.ok(paths.includes(`${name}.sqlite`),name);assert.ok(paths.includes('research-chats/thread-meta.json'));assert.ok(paths.includes('research-chats/trash/deleted-123.sqlite'));assert.ok(!paths.includes('hearth-mcp.token'));
 const made=backupResearch({home,now:tick,minFreeBytes:0});const verified=await verifyResearchBackup({dir:made.dir,readBack:restored=>{assert.equal(JSON.parse(readFileSync(join(restored,'research-chats','thread-meta.json'),'utf8')).title,'Saved title');const pins=new DatabaseSync(join(restored,'pins.sqlite'),{readOnly:true});try{assert.equal(pins.prepare('SELECT value FROM state').get().value,'retained')}finally{pins.close()}return {ok:true}}});assert.equal(verified.status,'restored',JSON.stringify(verified.problems));
});

test('dependent snapshots and evidence remain consistent when a source commits during a backup',async t=>{
 const home=deskHome(t),evidence=createEvidenceStore({home}),thread='0b9e7a8c-4f3e-4d2a-9c1b-2e5f6a7b8c9d',path=join(home,'research-chats',thread+'.sqlite'),chat=new DatabaseSync(path);let wrote=false;
 const at=(clock+=1000),stamp=new Date(at).toISOString().replace(/[-:]/g,'').replace(/\.\d+Z$/,'Z'),target=join(home,'research-backups','research-'+stamp);
 const made=backupResearch({home,now:()=>at,minFreeBytes:0,freeBytes:()=>{if(!wrote&&existsSync(join(target,'evidence.sqlite'))&&!existsSync(join(target,'research-chats',thread+'.sqlite'))){wrote=true;const args={asset:'ETH'},payload={price:100};const id=evidence.put({tool:'source',args,payload,threadId:thread});chat.prepare("INSERT INTO messages VALUES(2,'tool',?)").run(JSON.stringify({name:'source',args,evidence_id:id}))}return 1e12}});chat.close();evidence.close();
 const result=await verifyResearchBackup({dir:made.dir});assert.equal(result.status,'restored',JSON.stringify(result.problems));
});

test('restore rejects a dangling chat evidence reference even when all file hashes and SQLite integrity pass',async t=>{
 const home=deskHome(t),chat=new DatabaseSync(join(home,'research-chats','0b9e7a8c-4f3e-4d2a-9c1b-2e5f6a7b8c9d.sqlite'));chat.prepare("INSERT INTO messages VALUES(2,'tool',?)").run(JSON.stringify({name:'source',args:{},evidence_id:'ev_0000000000000000'}));chat.close();
 const made=backupResearch({home,now:tick,minFreeBytes:0});const result=await verifyResearchBackup({dir:made.dir,readBack:()=>({ok:true})});assert.equal(result.status,'failed');assert.match(result.problems.join(),/missing evidence/);
});

test('a failed restore preserves all older backup folders',async t=>{
 const home=deskHome(t),old=backupResearch({home,now:tick,minFreeBytes:0}),{dailyResearchBackup}=await import(BACKUP_MODULE);await dailyResearchBackup({recordMonitor(){}},{home},Math.floor((clock+120000)/1000),{maxAgeSeconds:0,backup:options=>backupResearch({...options,keep:1,minFreeBytes:0}),verify:async()=>({status:'failed',problems:['fixture failure']})});assert.equal(existsSync(old.dir),true);assert.equal(readdirSync(join(home,'research-backups')).length,2);
});

test('an interrupted verification retries the existing snapshot without creating more backup copies',async t=>{const home=deskHome(t),made=backupResearch({home,now:tick,minFreeBytes:0}),{dailyResearchBackup}=await import(BACKUP_MODULE);let copies=0;const result=await dailyResearchBackup({recordMonitor(){}},{home},Math.floor(clock/1000)+20,{backup:()=>{copies++;throw Error('must reuse snapshot')},verify:async({dir})=>{assert.equal(dir,made.dir);return {status:'failed',problems:['fixture failure']}}});assert.equal(result.status,'restore_failed');assert.equal(copies,0);assert.equal(readdirSync(join(home,'research-backups')).length,1)});

test('default application read-back rehydrates saved evidence rather than unavailable placeholders',async t=>{
 const home=deskHome(t),thread='0b9e7a8c-4f3e-4d2a-9c1b-2e5f6a7b8c9d',store=createEvidenceStore({home}),args={},payload={kind:'perp_funding',coin:'ETH',rate:0.0001},id=store.put({tool:'get_funding',args,payload,threadId:thread}),db=new DatabaseSync(join(home,'research-chats',thread+'.sqlite'));db.prepare("INSERT INTO messages VALUES(2,'tool',?)").run(JSON.stringify({name:'get_funding',args,evidence_id:id}));db.close();store.close();const made=backupResearch({home,now:tick,minFreeBytes:0});
 const original=process.env.RESEARCH_BACKUP_CHAT_MEMORY,actual=original||new URL('../research/chat-memory.mjs',import.meta.url).href,reader=join(home,'strict-reader.mjs');writeFileSync(reader,`import {createChatMemory as actual} from ${JSON.stringify(actual)};export function createChatMemory(options){const memory=actual(options),list=memory.list;memory.list=(...args)=>{const result=list(...args);if(JSON.stringify(result).includes('"kind":"evidence_unavailable"'))throw Error('evidence was not rehydrated');return result};return memory}`);process.env.RESEARCH_BACKUP_CHAT_MEMORY=reader;try{const result=await verifyResearchBackup({dir:made.dir});assert.equal(result.status,'restored',JSON.stringify(result.problems))}finally{if(original===undefined)delete process.env.RESEARCH_BACKUP_CHAT_MEMORY;else process.env.RESEARCH_BACKUP_CHAT_MEMORY=original}
});

test('restore follows run_code receipt references and rejects a missing inner source result',async t=>{
 const home=deskHome(t),store=createEvidenceStore({home}),args={},payload={kind:'code_run',ok:true,receipts:[{ok:true,tool:'get_funding',args:{},evidence_id:'ev_0000000000000000'}]},id=store.put({tool:'run_code',args,payload}),db=new DatabaseSync(join(home,'research-chats','0b9e7a8c-4f3e-4d2a-9c1b-2e5f6a7b8c9d.sqlite'));db.prepare("INSERT INTO messages VALUES(2,'tool',?)").run(JSON.stringify({name:'run_code',args,evidence_id:id}));db.close();store.close();const made=backupResearch({home,now:tick,minFreeBytes:0}),result=await verifyResearchBackup({dir:made.dir});assert.equal(result.status,'failed');assert.match(result.problems.join(),/receipt.*missing evidence/);
});

test('the stronger verifier rechecks cached backups made by the earlier verification scope',async t=>{const home=deskHome(t),made=backupResearch({home,now:tick,minFreeBytes:0});writeFileSync(join(made.dir,'restore-verified.json'),JSON.stringify({manifest_sha256:createHash('sha256').update(readFileSync(join(made.dir,'manifest.json'))).digest('hex'),verified_at:new Date().toISOString()}));let checked=0;const {dailyResearchBackup}=await import(BACKUP_MODULE);const result=await dailyResearchBackup({recordMonitor(){}},{home},Math.floor(clock/1000)+20,{backup:()=>{throw Error('must reuse snapshot')},verify:async options=>{checked++;return verifyResearchBackup(options)}});assert.equal(result.status,'ok');assert.equal(checked,1);assert.equal(JSON.parse(readFileSync(join(made.dir,'restore-verified.json'),'utf8')).verification_scope,'rehydrated-chat-and-nested-evidence/v1')});

test('restore also checks source handles in legacy inline run_code tool rows',async t=>{const home=deskHome(t),payload={kind:'code_run',ok:true,receipts:[{ok:true,tool:'get_funding',args:{},evidence_id:'ev_0000000000000000'}]},db=new DatabaseSync(join(home,'research-chats','0b9e7a8c-4f3e-4d2a-9c1b-2e5f6a7b8c9d.sqlite'));db.prepare("INSERT INTO messages VALUES(2,'tool',?)").run(JSON.stringify({name:'run_code',args:{},payload}));db.close();const made=backupResearch({home,now:tick,minFreeBytes:0}),result=await verifyResearchBackup({dir:made.dir});assert.equal(result.status,'failed');assert.match(result.problems.join(),/receipt.*missing evidence/)});

// A previous success cannot hide corruption found by a later restore drill.
test('a failed recheck removes the earlier successful restore proof',async()=>{const home=mkdtempSync(join(tmpdir(),'backup-proof-'));try{writeFileSync(join(home,'thelma-outcomes.json'),'{}');const made=backupResearch({home,minFreeBytes:0});assert.equal((await verifyResearchBackup({dir:made.dir})).status,'restored');assert.ok(existsSync(join(made.dir,'restore-verified.json')));writeFileSync(join(made.dir,'thelma-outcomes.json'),'[]');assert.equal((await verifyResearchBackup({dir:made.dir})).status,'failed');assert.equal(existsSync(join(made.dir,'restore-verified.json')),false)}finally{rmSync(home,{recursive:true,force:true})}});
