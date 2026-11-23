// Local research state; the public MCP never opens this database or the owner's journal.
import { spawn } from 'node:child_process';
import { randomUUID, createHash } from 'node:crypto';
import { chmodSync, mkdirSync, statfsSync } from 'node:fs';
import { dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { DatabaseSync } from 'node:sqlite';
import { validCustomResearchRule, validSensitivitySpec } from './research-rules.mjs';
import { ensureCatalogForward, forwardView } from './research-catalog-forward.mjs';
import { validateScenario } from '../research/core/scenario-builder.mjs';

const worker = fileURLToPath(new URL('./research-cli.mjs', import.meta.url));
export function createResearchJobs({ dbPath, storePath }) {
  mkdirSync(dirname(dbPath), { recursive: true, mode: 0o700 });
  const db = new DatabaseSync(dbPath);
  chmodSync(dbPath, 0o600);
  db.exec(`CREATE TABLE IF NOT EXISTS jobs (id TEXT PRIMARY KEY, status TEXT NOT NULL, request TEXT NOT NULL, result TEXT, error TEXT, created_at INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS catalog (id TEXT PRIMARY KEY, name TEXT NOT NULL, job_id TEXT NOT NULL, candidate TEXT NOT NULL, symbol TEXT NOT NULL, interval TEXT NOT NULL, saved_at INTEGER NOT NULL, retired INTEGER NOT NULL DEFAULT 0);
    CREATE TABLE IF NOT EXISTS workspace_catalog (id TEXT PRIMARY KEY, product TEXT NOT NULL, name TEXT NOT NULL, frozen_at INTEGER NOT NULL, record TEXT NOT NULL, last_observation TEXT);
    CREATE TABLE IF NOT EXISTS workspace_signal_lifecycle (catalog_id TEXT PRIMARY KEY, retired INTEGER NOT NULL, monitor_from INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS workspace_monitor (product TEXT PRIMARY KEY, checked_at INTEGER NOT NULL, status TEXT NOT NULL, report TEXT, error TEXT);
    CREATE TABLE IF NOT EXISTS polymarket_watches (id TEXT PRIMARY KEY, token_id TEXT NOT NULL, name TEXT NOT NULL, threshold REAL NOT NULL, op TEXT NOT NULL, frozen_at INTEGER NOT NULL, active INTEGER NOT NULL DEFAULT 1);
    CREATE TABLE IF NOT EXISTS polymarket_book_samples (watch_id TEXT NOT NULL, observed_at INTEGER NOT NULL, book TEXT NOT NULL, firing INTEGER, PRIMARY KEY(watch_id,observed_at));
    CREATE TABLE IF NOT EXISTS research_forest_experiments (id TEXT PRIMARY KEY, product TEXT NOT NULL, question TEXT NOT NULL, created_at INTEGER NOT NULL, request TEXT NOT NULL, result TEXT NOT NULL, dataset TEXT NOT NULL, sha256 TEXT NOT NULL, engine TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS research_threshold_experiments (id TEXT PRIMARY KEY, product TEXT NOT NULL, question TEXT NOT NULL, created_at INTEGER NOT NULL, request TEXT NOT NULL, result TEXT NOT NULL, dataset TEXT NOT NULL, sha256 TEXT NOT NULL, engine TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS research_lookback_experiments (id TEXT PRIMARY KEY, product TEXT NOT NULL, question TEXT NOT NULL, created_at INTEGER NOT NULL, request TEXT NOT NULL, result TEXT NOT NULL, dataset TEXT NOT NULL, sha256 TEXT NOT NULL, engine TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS research_relationship_experiments (id TEXT PRIMARY KEY, product TEXT NOT NULL, question TEXT NOT NULL, created_at INTEGER NOT NULL, request TEXT NOT NULL, result TEXT NOT NULL, dataset TEXT NOT NULL, sha256 TEXT NOT NULL, engine TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS research_label_experiments (id TEXT PRIMARY KEY, product TEXT NOT NULL, question TEXT NOT NULL, created_at INTEGER NOT NULL, request TEXT NOT NULL, result TEXT NOT NULL, dataset TEXT NOT NULL, sha256 TEXT NOT NULL, engine TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS research_maker_experiments (id TEXT PRIMARY KEY, question TEXT NOT NULL, created_at INTEGER NOT NULL, request TEXT NOT NULL, result TEXT NOT NULL, recording BLOB NOT NULL, sha256 TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS research_workspace_snapshots (id TEXT PRIMARY KEY, product TEXT NOT NULL, created_at INTEGER NOT NULL, last_used_at INTEGER NOT NULL, dataset TEXT NOT NULL, engine TEXT NOT NULL, source TEXT NOT NULL);
    CREATE TRIGGER IF NOT EXISTS retain_research_workspace_snapshots BEFORE DELETE ON research_workspace_snapshots BEGIN SELECT RAISE(IGNORE); END;
    CREATE TABLE IF NOT EXISTS research_comparisons (id TEXT PRIMARY KEY, product TEXT NOT NULL, question TEXT NOT NULL, created_at INTEGER NOT NULL, request TEXT NOT NULL, result TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS research_comparison_snapshots (comparison_id TEXT PRIMARY KEY, dataset TEXT NOT NULL, sha256 TEXT NOT NULL, engine TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS research_hypotheses (id TEXT PRIMARY KEY, product TEXT NOT NULL, statement TEXT NOT NULL, created_at INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS hypothesis_evidence (hypothesis_id TEXT NOT NULL, comparison_id TEXT NOT NULL, linked_at INTEGER NOT NULL, PRIMARY KEY(hypothesis_id,comparison_id));
    CREATE TABLE IF NOT EXISTS research_scenarios (id TEXT PRIMARY KEY, created_at INTEGER NOT NULL, scenario TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS workspace_signal_state (catalog_id TEXT NOT NULL, entity TEXT NOT NULL, at REAL NOT NULL, firing INTEGER NOT NULL, PRIMARY KEY(catalog_id,entity));
    CREATE TABLE IF NOT EXISTS workspace_signal_events (catalog_id TEXT NOT NULL, entity TEXT NOT NULL, at REAL NOT NULL, firing INTEGER NOT NULL, PRIMARY KEY(catalog_id,entity,at));`);
  ensureCatalogForward(db);
  const active = new Map();
  const readJob = id => {
    const row = db.prepare('SELECT * FROM jobs WHERE id = ?').get(id);
    if (!row) return { status: 'not_found' };
    return { id: row.id, status: row.status === 'running' && !active.has(id) ? 'running_unverified' : row.status, request: JSON.parse(row.request),
      result: row.result ? JSON.parse(row.result) : null, error: row.error, created_at: row.created_at };
  };
  function start({ symbol, from, to, rule = null, sensitivity = null, split = null, embargo_seconds = 0 }) {
    if (active.size) throw new Error('A research job is already running; wait for it to finish');
    if (!/^[A-Z0-9.\-]{1,16}$/.test(symbol) || !Number.isSafeInteger(from) || !Number.isSafeInteger(to) || from >= to || to > Math.floor(Date.now() / 1000)) throw new Error('Invalid symbol or time interval');
    if (rule !== null && !validCustomResearchRule(rule)) throw new Error('Invalid rule: use one or two distinct supported features and finite thresholds');
    if (sensitivity !== null && (!validSensitivitySpec(sensitivity) || rule !== null)) throw new Error('Invalid sensitivity specification');
    const effectiveSplit = split ?? from + (to - from) * 0.8;
    if ((split !== null && !Number.isSafeInteger(split)) || effectiveSplit <= from || effectiveSplit >= to || !Number.isSafeInteger(embargo_seconds) || embargo_seconds < 0 || effectiveSplit - embargo_seconds <= from) throw new Error('Invalid holdout split or embargo');
    const id = randomUUID(), request = { symbol, from, to, rule, sensitivity, split, embargo_seconds }, created = Math.floor(Date.now() / 1000);
    db.prepare('INSERT INTO jobs (id,status,request,created_at) VALUES (?, ?, ?, ?)').run(id, 'running', JSON.stringify(request), created);
    const args = [worker, storePath, symbol, String(from), String(to), rule === null ? '' : JSON.stringify(rule), split === null ? '' : String(split), String(embargo_seconds), sensitivity === null ? '' : JSON.stringify(sensitivity)];
    const child = spawn(process.execPath, args, { stdio: ['ignore', 'pipe', 'pipe'] });
    active.set(id, child);
    let stdout = '', stderr = '';
    child.stdout.on('data', data => { stdout += data; if (stdout.length > 1_000_000) child.kill(); });
    child.stderr.on('data', data => { stderr = (stderr + data).slice(-4000); });
    const finished = new Promise(resolve => {
      let error;
      child.on('error', e => { error = e.message; });
      child.on('close', code => {
        try {
          const result = code === 0 ? JSON.parse(stdout) : null;
          db.prepare('UPDATE jobs SET status=?, result=?, error=? WHERE id=?').run(result ? 'completed' : 'failed', result ? JSON.stringify(result) : null, result ? null : (error || stderr || `worker exited ${code}`).slice(0, 4000), id);
        } catch { db.prepare('UPDATE jobs SET status=?, error=? WHERE id=?').run('failed', 'Invalid worker result', id); }
        active.delete(id); resolve(readJob(id));
      });
    });
    return { id, status: 'running', finished };
  }
  function save({ job_id, candidate_id = 0, name }) {
    if (typeof name !== 'string' || !name.trim() || name.length > 100) throw new Error('Name must be 1–100 characters');
    const job = readJob(job_id);
    if (job.status !== 'completed') throw new Error('Job is not completed');
    const candidate = job.result.catalog.find(c => c.id === candidate_id);
    if (!candidate) throw new Error('Candidate not found in job');
    const id = randomUUID(), saved = Math.floor(Date.now() / 1000);
    db.prepare('INSERT INTO catalog (id,name,job_id,candidate,symbol,interval,saved_at) VALUES (?,?,?,?,?,?,?)')
      .run(id, name.trim(), job_id, JSON.stringify(candidate), job.result.symbol, JSON.stringify(job.result.interval), saved);
    return { id, name: name.trim(), job_id, candidate, symbol: job.result.symbol, interval: job.result.interval, saved_at: saved, retired: false, forward: { status: 'not_started' }, forward_status: 'not_started' };
  }
  function list() {
    return db.prepare('SELECT c.*, f.snapshot FROM catalog c LEFT JOIN catalog_forward f ON f.catalog_id = c.id ORDER BY c.saved_at DESC, c.id').all().map(row => {
      const forward = forwardView(row);
      return { id: row.id, name: row.name, job_id: row.job_id, candidate: JSON.parse(row.candidate), symbol: row.symbol, interval: JSON.parse(row.interval), saved_at: row.saved_at, retired: Boolean(row.retired), forward_status: forward.status, forward };
    });
  }
  function review() {
    const signals = list();
    const canonical = signal => {
      const rule = signal.candidate.rule;
      const conditions = rule?.conditions || (rule?.feature ? [rule] : null);
      return conditions ? JSON.stringify([signal.symbol, [...conditions]
        .sort((a, b) => a.feature.localeCompare(b.feature)).map(c => [c.feature, c.op, c.value])]) : null;
    };
    return { signals: signals.map(signal => {
      const key = canonical(signal);
      const matches = key === null ? [] : signals.filter(other => other.id !== signal.id && canonical(other) === key).map(other => other.id);
      const forward = signal.forward, train = signal.candidate.train?.mean_return_pct;
      const comparable = forward.status === 'monitoring' && forward.closed >= 10 && Number.isFinite(forward.mean_return_pct) && Number.isFinite(train);
      return { id: signal.id, symbol: signal.symbol, retired: signal.retired, exact_duplicates: matches,
        overlap: 'unavailable: per-observation firing history is not retained',
        firing: forward.last_signal ?? null, firing_change: 'unavailable: prior firing state is not retained',
        forward_status: forward.status, closed: forward.closed ?? 0,
        forward_minus_training_mean_pct: comparable ? forward.mean_return_pct - train : null,
        decay: comparable ? 'comparison_only' : 'insufficient_fresh_forward_samples',
        note: 'Comparison is descriptive, uses independently modeled trades, and is not proof of decay.' };
    }) };
  }
  function retire(id, retired) {
    const row = db.prepare('SELECT retired, saved_at FROM catalog WHERE id=?').get(id);
    if (!row) return { status: 'not_found' };
    if (Boolean(row.retired) === retired) return { id, retired };
    db.exec('BEGIN IMMEDIATE');
    try {
      const result = db.prepare('UPDATE catalog SET retired=? WHERE id=?').run(retired ? 1 : 0, id);
      if (!retired) db.prepare('INSERT INTO catalog_forward (catalog_id, revision, monitor_from, snapshot) VALUES (?, 1, ?, NULL) ON CONFLICT(catalog_id) DO UPDATE SET revision=revision+1, monitor_from=excluded.monitor_from, snapshot=NULL').run(id, Math.floor(Date.now() / 1000));
      db.exec('COMMIT');
      return result.changes ? { id, retired } : { status: 'not_found' };
    } catch (error) { db.exec('ROLLBACK'); throw error; }
  }
  function saveWorkspace({product,name,record}) {
    if (!['trenches','pinechart','thelma','pinechart_shadow_history','polymarket_watch'].includes(product) || typeof name !== 'string' || !name.trim() || name.length>100 || !record?.selection?.rule) throw new Error('Need a name and a scored workspace rule');
    const id=randomUUID(), frozen_at=Math.floor(Date.now()/1000);
    db.prepare('INSERT INTO workspace_catalog(id,product,name,frozen_at,record) VALUES(?,?,?,?,?)').run(id,product,name.trim(),frozen_at,JSON.stringify(record));
    return {id,product,name:name.trim(),frozen_at,selection:record.selection};
  }
  function listWorkspace(product,{includeRetired=false}={}) {
    return db.prepare('SELECT c.*, COALESCE(l.retired,0) AS retired, COALESCE(l.monitor_from,c.frozen_at) AS monitor_from FROM workspace_catalog c LEFT JOIN workspace_signal_lifecycle l ON l.catalog_id=c.id WHERE c.product=? AND (? OR COALESCE(l.retired,0)=0) ORDER BY c.frozen_at,c.id').all(product,includeRetired?1:0).map(row=>({id:row.id,product:row.product,name:row.name,frozen_at:row.frozen_at,monitor_from:row.monitor_from,retired:Boolean(row.retired),record:JSON.parse(row.record),last_observation:row.last_observation?JSON.parse(row.last_observation):null}));
  }
  function setWorkspaceRetired(product,id,retired){
    if(typeof retired!=='boolean')throw Error('Retirement state must be true or false');
    const entry=listWorkspace(product,{includeRetired:true}).find(item=>item.id===id);if(!entry)throw Error('Saved signal not found');
    if(entry.retired===retired)return {id,product,retired,monitor_from:entry.monitor_from};
    const monitor_from=retired?entry.monitor_from:Math.floor(Date.now()/1000);
    db.exec('BEGIN IMMEDIATE');try{
      db.prepare('INSERT INTO workspace_signal_lifecycle(catalog_id,retired,monitor_from) VALUES(?,?,?) ON CONFLICT(catalog_id) DO UPDATE SET retired=excluded.retired,monitor_from=excluded.monitor_from').run(id,retired?1:0,monitor_from);
      if(!retired){db.prepare('DELETE FROM workspace_signal_state WHERE catalog_id=?').run(id);db.prepare('UPDATE workspace_catalog SET last_observation=NULL WHERE id=?').run(id);}
      db.prepare('DELETE FROM workspace_monitor WHERE product=?').run(product==='polymarket_watch'?'polymarket_watch_rules':product);
      db.exec('COMMIT');return {id,product,retired,monitor_from};
    }catch(error){db.exec('ROLLBACK');throw error;}
  }
  function updateWorkspaceObservation(id, observation) {
    if (observation) db.prepare('UPDATE workspace_catalog SET last_observation=? WHERE id=?').run(JSON.stringify(observation),id);
  }
  function recordWorkspaceObservations(id, observations, latest, identityMigration=null) {
    db.exec('BEGIN IMMEDIATE');
    try {
      const states=new Map(db.prepare('SELECT entity,at,firing FROM workspace_signal_state WHERE catalog_id=?').all(id).map(row=>[row.entity,row]));
      const event=db.prepare('INSERT OR IGNORE INTO workspace_signal_events(catalog_id,entity,at,firing) VALUES(?,?,?,?)');
      const dirty=new Set();
      if(identityMigration){
        const {legacyPrefix,entity}=identityMigration;if(typeof legacyPrefix!=='string'||!legacyPrefix||typeof entity!=='string'||!entity)throw Error('Invalid observation identity migration');
        let newest=states.get(entity);const remove=db.prepare('DELETE FROM workspace_signal_state WHERE catalog_id=? AND entity=?');
        for(const [key,state] of states)if(key.startsWith(legacyPrefix)&&/^\d+$/.test(key.slice(legacyPrefix.length))){if(!newest||state.at>newest.at)newest=state;remove.run(id,key);states.delete(key);}
        if(newest){states.set(entity,{...newest,entity});dirty.add(entity);}
      }
      for(const item of observations) {
        const prior=states.get(item.entity);
        if(prior && item.at<=prior.at)continue;
        const continuous=item.continuous_since===undefined || (Number.isSafeInteger(item.continuous_since) && prior && prior.at>=item.continuous_since && item.at-prior.at<=900);
        if(!prior || (continuous && Boolean(prior.firing)!==item.firing))event.run(id,item.entity,item.at,item.firing?1:0);
        states.set(item.entity,{entity:item.entity,at:item.at,firing:item.firing?1:0});dirty.add(item.entity);
      }
      const upsert=db.prepare('INSERT INTO workspace_signal_state(catalog_id,entity,at,firing) VALUES(?,?,?,?) ON CONFLICT(catalog_id,entity) DO UPDATE SET at=excluded.at,firing=excluded.firing');
      for(const entity of dirty){const state=states.get(entity);upsert.run(id,entity,state.at,state.firing);}
      if(latest)db.prepare('UPDATE workspace_catalog SET last_observation=? WHERE id=?').run(JSON.stringify(latest),id);
      db.exec('COMMIT');
    } catch(error) {db.exec('ROLLBACK');throw error;}
    return db.prepare('SELECT entity,at,firing FROM workspace_signal_events WHERE catalog_id=? AND at>(SELECT COALESCE(l.monitor_from,c.frozen_at) FROM workspace_catalog c LEFT JOIN workspace_signal_lifecycle l ON l.catalog_id=c.id WHERE c.id=?) ORDER BY at DESC,entity LIMIT 100').all(id,id).reverse().map(event=>({...event,firing:Boolean(event.firing)}));
  }
  function createPolymarketWatch({token_id,name,threshold,op}) {
    if(typeof token_id!=='string'||!/^\d{1,78}$/.test(token_id)||typeof name!=='string'||!name.trim()||name.length>100||!Number.isFinite(threshold)||threshold<0||threshold>1||!['<','<=','>','>='].includes(op))throw Error('Provide an outcome token, name, midpoint threshold and operator');
    if(db.prepare('SELECT count(*) AS n FROM polymarket_watches WHERE active=1').get().n>=20)throw Error('At most 20 active Polymarket watches');
    const id=randomUUID(),frozen_at=Math.floor(Date.now()/1000);db.prepare('INSERT INTO polymarket_watches(id,token_id,name,threshold,op,frozen_at) VALUES(?,?,?,?,?,?)').run(id,token_id,name.trim(),threshold,op,frozen_at);return {id,token_id,name:name.trim(),threshold,op,frozen_at,active:true};
  }
  function listPolymarketWatches() {
    const now=Math.floor(Date.now()/1000);
    return db.prepare('SELECT * FROM polymarket_watches ORDER BY active DESC,frozen_at DESC,id LIMIT 100').all().map(row=>{
      const recent=db.prepare('SELECT observed_at,book,firing FROM polymarket_book_samples WHERE watch_id=? ORDER BY observed_at DESC LIMIT 2').all(row.id),sample=recent[0],prior=recent[1],count=db.prepare('SELECT count(*) AS n FROM polymarket_book_samples WHERE watch_id=?').get(row.id).n;
      const available=sample&&sample.firing!==null?sample:db.prepare('SELECT observed_at FROM polymarket_book_samples WHERE watch_id=? AND firing IS NOT NULL ORDER BY observed_at DESC LIMIT 1').get(row.id);
      const age=sample?now-sample.observed_at:null,availableAge=available?now-available.observed_at:null,freshness={status:age===null?'unavailable':age<0?'future':sample.firing===null?'unavailable':age>900?'stale':'fresh',age_seconds:age,stale_after_seconds:900,last_attempt_at:sample?.observed_at??null,last_available_at:available?.observed_at??null,available_age_seconds:availableAge};
      const firing_change=sample&&prior&&sample.observed_at-prior.observed_at<=900&&sample.firing!==null&&prior.firing!==null&&sample.firing!==prior.firing?(sample.firing?'started':'stopped'):null;
      return {...row,active:Boolean(row.active),samples:count,freshness,firing_change,latest:sample?{observed_at:sample.observed_at,...JSON.parse(sample.book),firing:sample.firing===null?null:Boolean(sample.firing)}:null};
    });
  }
  function recordPolymarketBook(id,book) {
    const watch=db.prepare('SELECT * FROM polymarket_watches WHERE id=? AND active=1').get(id);if(!watch)throw Error('Active watch not found');if(book?.kind!=='polymarket_book'||book.token_id!==watch.token_id)throw Error('Book token does not match watch');if(!Number.isSafeInteger(book.observed_at)||book.observed_at<=watch.frozen_at)throw Error('Book must be observed after watch creation');
    const bid=book.best_bid,ask=book.best_ask,valid=Number.isFinite(bid)&&Number.isFinite(ask)&&bid>=0&&ask<=1&&bid<=ask,midpoint=valid?(bid+ask)/2:null,threshold=watch.threshold,op=watch.op;
    const firing=midpoint===null?null:(op==='<'?midpoint<threshold:op==='<='?midpoint<=threshold:op==='>'?midpoint>threshold:midpoint>=threshold)?1:0;
    const sample={source:book.source||'Polymarket CLOB order book',best_bid:Number.isFinite(bid)?bid:null,best_ask:Number.isFinite(ask)?ask:null,midpoint,provider_timestamp:book.provider_timestamp??null,...(book.availability==='fetch_failed'&&!valid?{availability:'fetch_failed'}:{})};
    const inserted=db.prepare('INSERT OR IGNORE INTO polymarket_book_samples(watch_id,observed_at,book,firing) VALUES(?,?,?,?)').run(id,book.observed_at,JSON.stringify(sample),firing);return {observed_at:book.observed_at,...sample,firing:firing===null?null:Boolean(firing),recorded:inserted.changes>0};
  }
  function listPolymarketSamples(id,limit=50) {if(!Number.isSafeInteger(limit)||limit<1||limit>100)throw Error('Limit must be 1–100');if(!db.prepare('SELECT 1 FROM polymarket_watches WHERE id=?').get(id))throw Error('Watch not found');return db.prepare('SELECT observed_at,book,firing FROM polymarket_book_samples WHERE watch_id=? ORDER BY observed_at DESC LIMIT ?').all(id,limit).map(row=>({observed_at:row.observed_at,...JSON.parse(row.book),firing:row.firing===null?null:Boolean(row.firing)}));}
  function polymarketWatchReviewData(id,evaluated_at) {
    const watch=db.prepare('SELECT * FROM polymarket_watches WHERE id=?').get(id);if(!watch)throw Error('Watch not found');
    const rows=db.prepare('SELECT observed_at,book,firing FROM polymarket_book_samples WHERE watch_id=? AND observed_at<=? ORDER BY observed_at DESC LIMIT 10001').all(id,evaluated_at);
    return {watch:{...watch,active:Boolean(watch.active)},truncated:rows.length>10000,samples:rows.slice(0,10000).reverse().map(row=>({observed_at:row.observed_at,...JSON.parse(row.book),firing:row.firing===null?null:Boolean(row.firing)}))};
  }
  function retirePolymarketWatch(id) {const result=db.prepare('UPDATE polymarket_watches SET active=0 WHERE id=? AND active=1').run(id);return {id,retired:result.changes>0};}
  function recordMonitor(product, status, report, error, checked_at = Math.floor(Date.now()/1000)) {
    db.prepare('INSERT INTO workspace_monitor(product,checked_at,status,report,error) VALUES(?,?,?,?,?) ON CONFLICT(product) DO UPDATE SET checked_at=excluded.checked_at,status=excluded.status,report=excluded.report,error=excluded.error').run(product,checked_at,status,report?JSON.stringify(report):null,error || null);
  }
  function monitorStatus() {
    return db.prepare('SELECT * FROM workspace_monitor ORDER BY product').all().map(row=>({...row,stale:Date.now()/1000-row.checked_at>(row.product==='thelma_collector'?87300:900),report:row.report?JSON.parse(row.report):null}));
  }
  function saveForestExperiment({product,question,request,result,dataset,engine}) {
    const encoded=JSON.stringify(result),snapshot=JSON.stringify(dataset);
    if(Buffer.byteLength(encoded)>1000000)throw new Error('Forest evidence exceeds 1 MB');
    if(!snapshot||Buffer.byteLength(snapshot)>20000000||!engine?.sha256||!engine?.node)throw new Error('Forest snapshot exceeds 20 MB or lacks an engine fingerprint');
    const id=randomUUID(),created_at=Math.floor(Date.now()/1000),sha256=createHash('sha256').update(snapshot).digest('hex');
    db.prepare('INSERT INTO research_forest_experiments VALUES(?,?,?,?,?,?,?,?,?)').run(id,product,question,created_at,JSON.stringify(request),encoded,snapshot,sha256,JSON.stringify(engine));
    return getForestExperiment(id);
  }
  function getForestExperiment(id) {
    const row=db.prepare('SELECT id,product,question,created_at,request,result,sha256,engine FROM research_forest_experiments WHERE id=?').get(id);
    return row?{id:row.id,product:row.product,question:row.question,created_at:row.created_at,request:JSON.parse(row.request),result:JSON.parse(row.result),snapshot:{sha256:row.sha256,engine:JSON.parse(row.engine)}}:null;
  }
  function getForestExperimentSnapshot(id) {
    const row=db.prepare('SELECT dataset,sha256,engine FROM research_forest_experiments WHERE id=?').get(id);
    if(!row)return null;
    if(createHash('sha256').update(row.dataset).digest('hex')!==row.sha256)throw new Error('Forest snapshot fingerprint mismatch');
    return {dataset:JSON.parse(row.dataset),sha256:row.sha256,engine:JSON.parse(row.engine)};
  }
  function listForestExperiments() {return db.prepare('SELECT id,product,question,created_at,sha256 FROM research_forest_experiments ORDER BY created_at DESC,id LIMIT 50').all();}
  function saveThresholdExperiment({product,question,request,result,dataset,engine}) {
    const encoded=JSON.stringify(result),snapshot=JSON.stringify(dataset);
    if(Buffer.byteLength(encoded)>1000000||!snapshot||Buffer.byteLength(snapshot)>20000000||!engine?.sha256||!engine?.node)throw new Error('Threshold evidence exceeds its size limit or lacks an engine fingerprint');
    const id=randomUUID(),created_at=Math.floor(Date.now()/1000),sha256=createHash('sha256').update(snapshot).digest('hex');
    db.prepare('INSERT INTO research_threshold_experiments VALUES(?,?,?,?,?,?,?,?,?)').run(id,product,question,created_at,JSON.stringify(request),encoded,snapshot,sha256,JSON.stringify(engine));
    return getThresholdExperiment(id);
  }
  function getThresholdExperiment(id) {
    const row=db.prepare('SELECT id,product,question,created_at,request,result,sha256,engine FROM research_threshold_experiments WHERE id=?').get(id);
    return row?{id:row.id,product:row.product,question:row.question,created_at:row.created_at,request:JSON.parse(row.request),result:JSON.parse(row.result),snapshot:{sha256:row.sha256,engine:JSON.parse(row.engine)}}:null;
  }
  function getThresholdExperimentSnapshot(id) {
    const row=db.prepare('SELECT dataset,sha256,engine FROM research_threshold_experiments WHERE id=?').get(id);
    if(!row)return null;
    if(createHash('sha256').update(row.dataset).digest('hex')!==row.sha256)throw new Error('Threshold snapshot fingerprint mismatch');
    return {dataset:JSON.parse(row.dataset),sha256:row.sha256,engine:JSON.parse(row.engine)};
  }
  // A research_workspace call pins the mapped dataset it scored (content-addressed by its source selection and bytes) so a follow-up
  // scores the same rows instead of re-reading a source that may have moved. These are research history, not an LRU
  // cache. The trigger also ignores prune statements issued by older released clients sharing this database.
  function saveWorkspaceSnapshot({product,dataset,engine,source=null}) {
    const snapshot=JSON.stringify(dataset);
    if(!snapshot||Buffer.byteLength(snapshot)>20000000||!engine?.sha256)throw new Error('Workspace snapshot exceeds its size limit or lacks a mapping fingerprint');
    // The id covers the source selection too: two selections that map to the same rows are two snapshots.
    const selection=JSON.stringify(source??null),id=createHash('sha256').update(selection).update('\n').update(snapshot).digest('hex'),now=Math.floor(Date.now()/1000);
    const retained=getWorkspaceSnapshot(id);if(retained)return retained;
    const disk=statfsSync(dirname(dbPath));if(disk.bavail*disk.bsize-Buffer.byteLength(snapshot)<3*1024**3)throw new Error('Not enough free disk space to retain workspace snapshot');
    db.prepare('INSERT INTO research_workspace_snapshots VALUES(?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET last_used_at=excluded.last_used_at').run(id,product,now,now,snapshot,JSON.stringify(engine),selection);
    return getWorkspaceSnapshot(id);
  }
  function getWorkspaceSnapshot(id) {
    const row=db.prepare('SELECT id,product,created_at,dataset,engine,source FROM research_workspace_snapshots WHERE id=?').get(id);
    if(!row)return null;
    if(createHash('sha256').update(row.source).update('\n').update(row.dataset).digest('hex')!==row.id)throw new Error('Workspace snapshot fingerprint mismatch');
    return {id:row.id,product:row.product,created_at:row.created_at,dataset:JSON.parse(row.dataset),engine:JSON.parse(row.engine),source:JSON.parse(row.source)};
  }
  function listThresholdExperiments(){return db.prepare('SELECT id,product,question,created_at,sha256 FROM research_threshold_experiments ORDER BY created_at DESC,id LIMIT 50').all();}
  function saveRelationshipExperiment({product,question,request,result,dataset,engine}) {
    const encoded=JSON.stringify(result),snapshot=JSON.stringify(dataset);
    if(Buffer.byteLength(encoded)>1000000||!snapshot||Buffer.byteLength(snapshot)>20000000||!engine?.sha256||!engine?.node)throw Error('Relationship evidence exceeds its size limit or lacks an engine fingerprint');
    const id=randomUUID(),created_at=Math.floor(Date.now()/1000),sha256=createHash('sha256').update(snapshot).digest('hex');
    db.prepare('INSERT INTO research_relationship_experiments VALUES(?,?,?,?,?,?,?,?,?)').run(id,product,question,created_at,JSON.stringify(request),encoded,snapshot,sha256,JSON.stringify(engine));
    return getRelationshipExperiment(id);
  }
  function getRelationshipExperiment(id) {
    const row=db.prepare('SELECT id,product,question,created_at,request,result,sha256,engine FROM research_relationship_experiments WHERE id=?').get(id);
    return row?{...row,request:JSON.parse(row.request),result:JSON.parse(row.result),snapshot:{sha256:row.sha256,engine:JSON.parse(row.engine)}}:null;
  }
  function getRelationshipSnapshot(id) {
    const row=db.prepare('SELECT dataset,sha256,engine FROM research_relationship_experiments WHERE id=?').get(id);if(!row)return null;
    if(createHash('sha256').update(row.dataset).digest('hex')!==row.sha256)throw Error('Relationship snapshot fingerprint mismatch');
    return {dataset:JSON.parse(row.dataset),sha256:row.sha256,engine:JSON.parse(row.engine)};
  }
  function listRelationshipExperiments(){return db.prepare('SELECT id,product,question,created_at,sha256 FROM research_relationship_experiments ORDER BY created_at DESC,id LIMIT 50').all();}
  function saveLabelExperiment({product,question,request,result,dataset,engine}) {
    const encoded=JSON.stringify(result),snapshot=JSON.stringify(dataset);
    if(Buffer.byteLength(encoded)>1000000||!snapshot||Buffer.byteLength(snapshot)>20000000||!engine?.sha256||!engine?.node)throw Error('Label evidence exceeds its size limit or lacks an engine fingerprint');
    const id=randomUUID(),created_at=Math.floor(Date.now()/1000),sha256=createHash('sha256').update(snapshot).digest('hex');
    db.prepare('INSERT INTO research_label_experiments VALUES(?,?,?,?,?,?,?,?,?)').run(id,product,question,created_at,JSON.stringify(request),encoded,snapshot,sha256,JSON.stringify(engine));
    return getLabelExperiment(id);
  }
  function getLabelExperiment(id){const row=db.prepare('SELECT id,product,question,created_at,request,result,sha256,engine FROM research_label_experiments WHERE id=?').get(id);return row?{...row,request:JSON.parse(row.request),result:JSON.parse(row.result),snapshot:{sha256:row.sha256,engine:JSON.parse(row.engine)}}:null;}
  function getLabelSnapshot(id){const row=db.prepare('SELECT dataset,sha256,engine FROM research_label_experiments WHERE id=?').get(id);if(!row)return null;if(createHash('sha256').update(row.dataset).digest('hex')!==row.sha256)throw Error('Label snapshot fingerprint mismatch');return {dataset:JSON.parse(row.dataset),sha256:row.sha256,engine:JSON.parse(row.engine)};}
  function listLabelExperiments(){return db.prepare('SELECT id,product,question,created_at,sha256 FROM research_label_experiments ORDER BY created_at DESC,id LIMIT 50').all();}
  function saveLookbackExperiment({product,question,request,result,dataset,engine}) {
    const encoded=JSON.stringify(result),snapshot=JSON.stringify(dataset);
    if(Buffer.byteLength(encoded)>1000000||!snapshot||Buffer.byteLength(snapshot)>20000000||!engine?.sha256||!engine?.node)throw Error('Lookback evidence exceeds its size limit or lacks an engine fingerprint');
    const id=randomUUID(),created_at=Math.floor(Date.now()/1000),sha256=createHash('sha256').update(snapshot).digest('hex');
    db.prepare('INSERT INTO research_lookback_experiments VALUES(?,?,?,?,?,?,?,?,?)').run(id,product,question,created_at,JSON.stringify(request),encoded,snapshot,sha256,JSON.stringify(engine));
    return getLookbackExperiment(id);
  }
  function getLookbackExperiment(id) {
    const row=db.prepare('SELECT id,product,question,created_at,request,result,sha256,engine FROM research_lookback_experiments WHERE id=?').get(id);
    return row?{...row,request:JSON.parse(row.request),result:JSON.parse(row.result),snapshot:{sha256:row.sha256,engine:JSON.parse(row.engine)}}:null;
  }
  function getLookbackSnapshot(id) {
    const row=db.prepare('SELECT dataset,sha256,engine FROM research_lookback_experiments WHERE id=?').get(id);if(!row)return null;
    if(createHash('sha256').update(row.dataset).digest('hex')!==row.sha256)throw Error('Lookback snapshot fingerprint mismatch');
    return {dataset:JSON.parse(row.dataset),sha256:row.sha256,engine:JSON.parse(row.engine)};
  }
  function listLookbackExperiments(){return db.prepare('SELECT id,product,question,created_at,sha256 FROM research_lookback_experiments ORDER BY created_at DESC,id LIMIT 50').all();}
  function saveComparison({product,question,request,result,dataset=null,engine=null}) {
    const id=randomUUID(),created_at=Math.floor(Date.now()/1000);
    const encoded=JSON.stringify(result);if(Buffer.byteLength(encoded)>1000000)throw new Error('Comparison evidence exceeds 1 MB');
    const snapshot=dataset===null?null:JSON.stringify(dataset);
    if(snapshot!==null&&(!engine?.sha256||!engine?.node||Buffer.byteLength(snapshot)>20000000))throw new Error('Comparison snapshot exceeds 20 MB or lacks an engine fingerprint');
    const digest=snapshot===null?null:createHash('sha256').update(snapshot).digest('hex');
    db.exec('BEGIN IMMEDIATE');try {
      db.prepare('INSERT INTO research_comparisons VALUES(?,?,?,?,?,?)').run(id,product,question,created_at,JSON.stringify(request),encoded);
      if(snapshot!==null)db.prepare('INSERT INTO research_comparison_snapshots VALUES(?,?,?,?)').run(id,snapshot,digest,JSON.stringify(engine));
      db.exec('COMMIT');
    } catch(error){db.exec('ROLLBACK');throw error;}
    return getComparison(id);
  }
  function getComparison(id) {const row=db.prepare('SELECT * FROM research_comparisons WHERE id=?').get(id);if(!row)return null;const snapshot=db.prepare('SELECT sha256,engine FROM research_comparison_snapshots WHERE comparison_id=?').get(id);return {...row,request:JSON.parse(row.request),result:JSON.parse(row.result),...(snapshot?{snapshot:{sha256:snapshot.sha256,engine:JSON.parse(snapshot.engine),schema:row.product==='polymarket'?'polymarket_history':'research-dataset/v1'}}:{})};}
  function getComparisonSnapshot(id) {const row=db.prepare('SELECT * FROM research_comparison_snapshots WHERE comparison_id=?').get(id);if(!row)return null;if(createHash('sha256').update(row.dataset).digest('hex')!==row.sha256)throw new Error('Comparison snapshot fingerprint mismatch');return {dataset:JSON.parse(row.dataset),sha256:row.sha256,engine:JSON.parse(row.engine)};}
  function listComparisons() {return db.prepare('SELECT id,product,question,created_at FROM research_comparisons ORDER BY created_at DESC,id LIMIT 50').all();}
  function createHypothesis({product,statement}) {if(!['trenches','pinechart','thelma'].includes(product)||typeof statement!=='string'||!statement.trim()||statement.length>2000)throw new Error('A product and hypothesis statement are required');const id=randomUUID(),created_at=Math.floor(Date.now()/1000);db.prepare('INSERT INTO research_hypotheses VALUES(?,?,?,?)').run(id,product,statement.trim(),created_at);return {id,product,statement:statement.trim(),created_at};}
  function getHypothesis(id) {const row=db.prepare('SELECT * FROM research_hypotheses WHERE id=?').get(id);if(!row)throw new Error('Hypothesis not found');return {...row,evidence:db.prepare('SELECT c.id,c.product,c.question,c.created_at,e.linked_at FROM hypothesis_evidence e JOIN research_comparisons c ON c.id=e.comparison_id WHERE e.hypothesis_id=? ORDER BY e.linked_at,c.id').all(id)};}
  function linkEvidence(hypothesis_id,comparison_id) {const hypothesis=getHypothesis(hypothesis_id),comparison=getComparison(comparison_id);if(!comparison)throw new Error('Comparison not found');if(hypothesis.product!==comparison.product)throw new Error('Evidence and hypothesis must use the same product');db.prepare('INSERT OR IGNORE INTO hypothesis_evidence VALUES(?,?,?)').run(hypothesis_id,comparison_id,Math.floor(Date.now()/1000));return getHypothesis(hypothesis_id);}
  function listHypotheses() {return db.prepare('SELECT * FROM research_hypotheses ORDER BY created_at DESC,id LIMIT 50').all();}
  function saveScenario(input){const scenario=validateScenario(input);if(input.id!==undefined){if(typeof input.id!=='string'||input.id.length>100)throw new Error('Invalid scenario ID');const existing=db.prepare('SELECT created_at FROM research_scenarios WHERE id=?').get(input.id);if(!existing)throw new Error('Scenario not found');db.prepare('UPDATE research_scenarios SET scenario=? WHERE id=?').run(JSON.stringify(scenario),input.id);return {id:input.id,created_at:existing.created_at,scenario};}const id=randomUUID(),created_at=Math.floor(Date.now()/1000);db.prepare('INSERT INTO research_scenarios VALUES(?,?,?)').run(id,created_at,JSON.stringify(scenario));return {id,created_at,scenario};}
  function listScenarios(){return db.prepare('SELECT * FROM research_scenarios ORDER BY created_at DESC,id LIMIT 30').all().map(row=>({...row,scenario:JSON.parse(row.scenario)}));}
  function saveMakerExperiment({question,request,result,recording}){
    if(typeof question!=='string'||!question.trim()||question.length>2000)throw Error('A research question is required');
    const bytes=Buffer.from(recording),sha256=createHash('sha256').update(bytes).digest('hex'),encoded=JSON.stringify(result);
    if(!bytes.length||bytes.length>16*1024*1024||Buffer.byteLength(encoded)>1000000||result?.recording?.file_sha256!==sha256)throw Error('Maker evidence is too large or does not match the recording');
    const id=randomUUID(),created_at=Math.floor(Date.now()/1000);db.prepare('INSERT INTO research_maker_experiments VALUES(?,?,?,?,?,?,?)').run(id,question.trim(),created_at,JSON.stringify(request),encoded,bytes,sha256);return getMakerExperiment(id);
  }
  function getMakerExperiment(id){const row=db.prepare('SELECT id,question,created_at,request,result,sha256 FROM research_maker_experiments WHERE id=?').get(id);return row?{id:row.id,question:row.question,created_at:row.created_at,request:JSON.parse(row.request),result:JSON.parse(row.result),snapshot:{sha256:row.sha256}}:null;}
  function getMakerRecording(id){const row=db.prepare('SELECT recording,sha256 FROM research_maker_experiments WHERE id=?').get(id);if(!row)return null;const bytes=Buffer.from(row.recording);if(createHash('sha256').update(bytes).digest('hex')!==row.sha256)throw Error('Maker recording fingerprint mismatch');return bytes;}
  function listMakerExperiments(){return db.prepare('SELECT id,question,created_at,sha256 FROM research_maker_experiments ORDER BY created_at DESC,id LIMIT 50').all();}
  return { saveWorkspaceSnapshot, getWorkspaceSnapshot, createPolymarketWatch, listPolymarketWatches, listPolymarketSamples, polymarketWatchReviewData, recordPolymarketBook, retirePolymarketWatch, start, get: readJob, save, list, review, retire, saveWorkspace, listWorkspace, setWorkspaceRetired, updateWorkspaceObservation, recordWorkspaceObservations, recordMonitor, monitorStatus, saveForestExperiment, getForestExperiment, getForestExperimentSnapshot, listForestExperiments, saveThresholdExperiment, getThresholdExperiment, getThresholdExperimentSnapshot, listThresholdExperiments, saveRelationshipExperiment,getRelationshipExperiment,getRelationshipSnapshot,listRelationshipExperiments,saveLabelExperiment,getLabelExperiment,getLabelSnapshot,listLabelExperiments,saveLookbackExperiment,getLookbackExperiment,getLookbackSnapshot,listLookbackExperiments,saveMakerExperiment,getMakerExperiment,getMakerRecording,listMakerExperiments,saveComparison, getComparison, getComparisonSnapshot, listComparisons, createHypothesis, getHypothesis, linkEvidence, listHypotheses, saveScenario, listScenarios, async close() { await Promise.all([...active.values()].map(child => new Promise(resolve => { child.once('close', resolve); child.kill(); }))); db.close(); } };
}
