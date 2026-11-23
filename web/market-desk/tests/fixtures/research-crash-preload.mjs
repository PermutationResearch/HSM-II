// Test-only fault injection. The production server and SQLite transactions remain unmodified.
import {DatabaseSync} from 'node:sqlite';
import {appendFileSync,writeSync} from 'node:fs';
import {join} from 'node:path';
const target=process.env.RESEARCH_CRASH_PHASE,pending=new WeakMap(),writebacks=new WeakSet();
function checkpoint(phase){if(phase!==target)return;writeSync(1,`__CRASH_CHECKPOINT__:${phase}\n`);Atomics.wait(new Int32Array(new SharedArrayBuffer(4)),0,0)}
const prepare=DatabaseSync.prototype.prepare,exec=DatabaseSync.prototype.exec;
DatabaseSync.prototype.prepare=function(sql){const db=this,statement=prepare.call(db,sql),run=statement.run;
 if(/INSERT OR IGNORE INTO session_writebacks/.test(sql))statement.run=function(...args){const result=run.apply(this,args);writebacks.add(db);checkpoint('writeback_before_commit');return result};
 if(/INSERT INTO session_steps|UPDATE session_steps SET status='done'|INSERT INTO session_log/.test(sql))statement.run=function(...args){const result=run.apply(this,args);let phase;
  if(/INSERT INTO session_steps/.test(sql)&&args[2]==='tool')phase='tool_intent';
  if(/UPDATE session_steps/.test(sql)){if(args[1])phase='tool_result';else if(args[0]&&JSON.parse(args[0])?.records)phase='model_result';}
  if(/INSERT INTO session_log/.test(sql)&&['received','final'].includes(args[2]))phase=args[2]==='received'?'inbox':'final';
  if(/INSERT INTO session_log/.test(sql)&&args[2]==='received'&&prepare.call(db,'SELECT body FROM inbox WHERE id=?').get(args[1])?.body.includes('fifth queued'))phase='queued_child_received';
  if(/INSERT INTO session_steps|UPDATE session_steps/.test(sql)){
   const turn=/INSERT INTO/.test(sql)?args[0]:args.at(-2);
   const child=prepare.call(db,'SELECT parent_turn_id FROM session_turns WHERE id=?').get(turn)?.parent_turn_id;
   if(child){
    if(/INSERT INTO/.test(sql)&&String(args[2]).startsWith('model:'))phase='child_model_intent';
    else if(phase==='tool_intent')phase='child_tool_intent';
    else if(phase==='tool_result')phase='child_tool_result';
    else if(phase==='model_result')phase='child_model_result';
    else if(args.at(-1)==='child-result')phase='child_result';
   }
  }
  if(phase){pending.set(db,phase);checkpoint(phase+'_before_commit')}return result};
 if(/^UPDATE async_tasks SET status=\?/.test(sql))statement.run=function(...args){const result=run.apply(this,args);if(args[0]==='done'&&prepare.call(db,'SELECT kind FROM async_tasks WHERE id=?').get(args.at(-1))?.kind==='agent')checkpoint('child_task_result_committed');return result};
 if(/INSERT\s+(?:OR\s+IGNORE\s+)?INTO\s+(?:messages|evidence)\s*\(/i.test(sql))statement.run=function(...args){const result=run.apply(this,args);let phase;
  if(/INTO\s+evidence\s*\(/i.test(sql))phase='evidence';else phase={user:'question',tool:'chat_tool',talk:'answer'}[args[1]];
  if(phase){pending.set(db,phase);checkpoint(phase+'_before_commit')}return result};return statement};
DatabaseSync.prototype.exec=function(sql){const result=exec.call(this,sql);if(/^COMMIT\b/i.test(sql.trim())){const phase=pending.get(this);pending.delete(this);if(writebacks.has(this)){writebacks.delete(this);checkpoint('writeback_committed');}if(phase)checkpoint(phase+'_committed')}return result};
globalThis.fetch=async url=>{
 if(!String(url).startsWith('https://clob.polymarket.com/book?'))throw Error('Crash fixture blocks external requests');
 appendFileSync(join(process.env.MARKET_DESK_HOME,'source-calls.ndjson'),JSON.stringify({event:'dispatch'})+'\n');checkpoint(target==='async_source_dispatched'?'async_source_dispatched':'source_dispatched');
 if(process.env.RESEARCH_FAKE_SOURCE_DELAY_MS)await new Promise(r=>setTimeout(r,Number(process.env.RESEARCH_FAKE_SOURCE_DELAY_MS)));
 const response=new Response(JSON.stringify({asset_id:'123',bids:[{price:'0.2',size:'5'}],asks:[{price:'0.3',size:'6'}]}));appendFileSync(join(process.env.MARKET_DESK_HOME,'source-calls.ndjson'),JSON.stringify({event:'returned'})+'\n');checkpoint('source_returned');return response;
};
