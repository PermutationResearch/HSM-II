// Test-only fault injection. The production server and SQLite transactions remain unmodified.
import {DatabaseSync} from 'node:sqlite';
import {appendFileSync,writeSync} from 'node:fs';
import {join} from 'node:path';
const target=process.env.RESEARCH_CRASH_PHASE,pending=new WeakMap();
function checkpoint(phase){if(phase!==target)return;writeSync(1,`__CRASH_CHECKPOINT__:${phase}\n`);Atomics.wait(new Int32Array(new SharedArrayBuffer(4)),0,0)}
const prepare=DatabaseSync.prototype.prepare,exec=DatabaseSync.prototype.exec;
DatabaseSync.prototype.prepare=function(sql){const db=this,statement=prepare.call(db,sql),run=statement.run;
 if(/INSERT\s+(?:OR\s+IGNORE\s+)?INTO\s+(?:messages|evidence)\s*\(/i.test(sql))statement.run=function(...args){const result=run.apply(this,args);let phase;
  if(/INTO\s+evidence\s*\(/i.test(sql))phase='evidence';else phase={user:'question',tool:'chat_tool',talk:'answer'}[args[1]];
  if(phase){pending.set(db,phase);checkpoint(phase+'_before_commit')}return result};return statement};
DatabaseSync.prototype.exec=function(sql){const result=exec.call(this,sql);if(/^COMMIT\b/i.test(sql.trim())){const phase=pending.get(this);pending.delete(this);if(phase)checkpoint(phase+'_committed')}return result};
globalThis.fetch=async url=>{
 if(!String(url).startsWith('https://clob.polymarket.com/book?'))throw Error('Crash fixture blocks external requests');
 appendFileSync(join(process.env.MARKET_DESK_HOME,'source-calls.ndjson'),JSON.stringify({event:'dispatch'})+'\n');checkpoint(target==='async_source_dispatched'?'async_source_dispatched':'source_dispatched');
 const response=new Response(JSON.stringify({asset_id:'123',bids:[{price:'0.2',size:'5'}],asks:[{price:'0.3',size:'6'}]}));appendFileSync(join(process.env.MARKET_DESK_HOME,'source-calls.ndjson'),JSON.stringify({event:'returned'})+'\n');checkpoint('source_returned');return response;
};
