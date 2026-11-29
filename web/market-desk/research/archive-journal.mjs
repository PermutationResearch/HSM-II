// Bounded copy of already recorded public observations; the live journal is read-only.
import { existsSync, statSync, statfsSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { openResearchPitStore } from '../research-pit-store.mjs';
const FLOOR=3*1024**3, WRITE_RESERVE=8*1024**2;
export function archiveJournalBatch({source,archive,freeBytes=path=>{const s=statfsSync(path);return s.bavail*s.bsize;},minFree=FLOOR,maxBytes=Infinity}) {
  if(!source||!archive||resolve(source)===resolve(archive))throw new Error('A separate archive path and journal are required');
  if(!existsSync(source))return {status:'source_unavailable'};
  const available=freeBytes(dirname(archive));
  if(available<minFree+WRITE_RESERVE)return {status:'paused_low_disk',minimum_free_bytes:minFree};
  const bytes=[archive,archive+'-wal',archive+'-shm'].reduce((sum,p)=>sum+(existsSync(p)?statSync(p).size:0),0);
  if(bytes+WRITE_RESERVE>=maxBytes)return {status:'paused_size_limit',max_bytes:maxBytes};
  const file=statSync(source), identity=`${file.dev}:${file.ino}`;
  const original=new DatabaseSync(source,{readOnly:true});let pit,meta;
  try {
    if(original.prepare("SELECT value FROM meta WHERE key='schema'").get()?.value!=='harness-store/v1')throw new Error('Source is not a harness journal');
    pit=openResearchPitStore(archive);meta=new DatabaseSync(archive);meta.exec('PRAGMA busy_timeout=5000');
    const get=meta.prepare('SELECT value FROM meta WHERE key=?'),set=meta.prepare('INSERT INTO meta(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value');
    const known=get.get('journal_identity')?.value, cursor=Number(get.get('journal_checkpoint')?.value||0);
    if(known&&known!==identity)throw new Error('Journal identity changed; archive requires operator review');
    const max=original.prepare('SELECT COALESCE(MAX(id),0) AS value FROM observations').get().value;
    if(cursor>max)throw new Error('Journal checkpoint exceeds current source; archive requires operator review');
    const pending=original.prepare(`SELECT id,source,kind,key,observed_at,fetched_at,max_age_s,value FROM observations WHERE id>? AND ((kind='quote' AND source='robinhood/rhj/prices') OR (kind='pool' AND source='robinhood-chain/eth_call') OR (kind='stock_flow_15m' AND source='market-desk/stocks/flow')) ORDER BY id LIMIT 250`).all(cursor);
    const rows=[];let budget=Math.min(1024**2,maxBytes-bytes-WRITE_RESERVE,available-minFree-WRITE_RESERVE);
    for(const row of pending){const estimate=4*Buffer.byteLength(row.value)+4096;if(estimate>budget)break;rows.push(row);budget-=estimate;}
    if(pending.length&&!rows.length)return available-minFree-WRITE_RESERVE<=maxBytes-bytes-WRITE_RESERVE
      ? {status:'paused_low_disk',minimum_free_bytes:minFree}
      : {status:'paused_size_limit',max_bytes:maxBytes};
    const result=pit.record(rows.map(row=>({...row,value:JSON.parse(row.value)})));
    meta.exec('BEGIN');try{set.run('journal_identity',identity);if(rows.length)set.run('journal_checkpoint',String(rows.at(-1).id));const rejected=Number(get.get('journal_rejected')?.value||0)+result.rejected;set.run('journal_rejected',String(rejected));meta.exec('COMMIT');}catch(e){meta.exec('ROLLBACK');throw e;}
    const nextCursor=rows.length?rows.at(-1).id:cursor;
    const backlog=original.prepare(`SELECT COUNT(*) AS count, MIN(fetched_at) AS oldest FROM observations WHERE id>? AND ((kind='quote' AND source='robinhood/rhj/prices') OR (kind='pool' AND source='robinhood-chain/eth_call') OR (kind='stock_flow_15m' AND source='market-desk/stocks/flow'))`).get(nextCursor);
    return {status:result.rejected?'partial_rejections':backlog.count?'catching_up':'ok',scanned:rows.length,added:result.added,rejected:result.rejected,pending_records:backlog.count,oldest_pending_at:backlog.oldest,max_bytes:Number.isFinite(maxBytes)?maxBytes:null,minimum_free_bytes:minFree};
  } finally {meta?.close();pit?.close();original.close();}
}

// Preserve each batch's disk and identity checks while allowing bounded catch-up.
export function archiveJournalCatchUp(options,{maxBatches=24,maxElapsedMs=4000}={}) {
  if(!Number.isSafeInteger(maxBatches)||maxBatches<1||maxBatches>24||!Number.isFinite(maxElapsedMs)||maxElapsedMs<=0||maxElapsedMs>4000)throw new Error('Invalid catch-up bounds');
  const start=performance.now();let batches=0,scanned=0,added=0,rejected=0,last;
  do {
    last=archiveJournalBatch(options);batches++;scanned+=last.scanned||0;added+=last.added||0;rejected+=last.rejected||0;
    if(last.status!=='catching_up'||!last.scanned)break;
  } while(batches<maxBatches&&performance.now()-start<maxElapsedMs);
  return {...last,batches,scanned,added,rejected,elapsed_ms:Math.round(performance.now()-start),batch_limit:maxBatches,time_budget_ms:maxElapsedMs};
}
