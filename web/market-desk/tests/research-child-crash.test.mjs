import {test} from 'node:test';
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdtempSync,writeFileSync,readFileSync,existsSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {childProvider} from './fixtures/research-child-provider.mjs';
import {checkBackupReferences} from '../research/research-backup-references.mjs';
const THREAD='ff306624-f07e-44fa-98de-b2a5deae9946';
function boot(home,phase,extra={}){
 const child=spawn(process.execPath,['--import',new URL('./fixtures/research-crash-preload.mjs',import.meta.url).href,new URL('../research/local-workspace-server.mjs',import.meta.url).pathname],{env:{PATH:process.env.PATH,HOME:home,MARKET_DESK_HOME:home,RESEARCH_HOME:home,MARKET_DESK_RESEARCH_STORE:join(home,'harness.sqlite'),RESEARCH_CODEX_BIN:join(home,'codex'),RESEARCH_WORKSPACE_PORT:'0',NODE_TEST_CONTEXT:'child-crash',RESEARCH_CRASH_PHASE:phase,RESEARCH_MEMORY_WAIT_MS:'1',RESEARCH_FAKE_SOURCE_DELAY_MS:'200',...extra},stdio:['ignore','pipe','pipe']});
 let output='',errors='';const listeners=new Set();
 child.stdout.on('data',b=>{output+=b;for(const listener of listeners)listener();});child.stderr.on('data',b=>errors+=b);
 const wait=pattern=>new Promise((resolve,reject)=>{const timer=setTimeout(()=>finish(Error('Checkpoint timeout: '+pattern+' '+errors.slice(-1200))),15000),exited=()=>finish(Error(errors.slice(-1200))),check=()=>{const found=output.match(pattern);if(found)finish(null,found);};function finish(error,value){clearTimeout(timer);listeners.delete(check);child.off('exit',exited);error?reject(error):resolve(value);}listeners.add(check);child.once('exit',exited);check();});
 return {child,wait,url:async()=>(await wait(/Research workspace: (http:\/\/127\.0\.0\.1:\d+\/[a-f0-9]+\/)/))[1]};
}
async function kill(child){if(child.exitCode!==null||child.signalCode)return;const done=once(child,'exit');child.kill('SIGKILL');await done;}
function sources(home){const path=join(home,'source-calls.ndjson');return existsSync(path)?readFileSync(path,'utf8').trim().split('\n').map(JSON.parse).filter(r=>r.event==='dispatch').length:0;}
test('real child crash recovery resumes retained results and never retries ambiguous source calls',{timeout:180000},async t=>{
 for(const phase of ['child_model_intent_committed','child_model_result_committed','child_tool_intent_committed','child_tool_result_committed','child_result_committed','child_task_result_committed'])await t.test(phase,async()=>{
  const home=mkdtempSync(join(tmpdir(),'child-crash-'));writeFileSync(join(home,'codex'),'#!/usr/bin/env node\n('+childProvider.toString()+')();\n',{mode:0o700});
  let first,restored;
  try{
   first=boot(home,phase);const url=await first.url();
   const asked=fetch(url+'ask',{method:'POST',headers:{origin:new URL(url).origin,'content-type':'application/json'},body:JSON.stringify({thread_id:THREAD,message_id:'once',provider:'codex',question:'Delegate an ETH book read to a child and collect its result.'})}).then(r=>r.text()).catch(()=>null);
   await first.wait(new RegExp('__CRASH_CHECKPOINT__:'+phase));await kill(first.child);await asked;
   const before=sources(home);
   restored=boot(home,'');const reopened=await restored.url();
   let row,task;for(let i=0;i<300;i++){
    const journal=new DatabaseSync(join(home,'sessions.sqlite'),{readOnly:true}),tasks=new DatabaseSync(join(home,'async-tasks.sqlite'),{readOnly:true});
    try{row=journal.prepare('SELECT status FROM session_turns WHERE parent_turn_id IS NOT NULL').get();task=tasks.prepare("SELECT status FROM async_tasks WHERE kind='agent'").get();}finally{journal.close();tasks.close();}
    if(row&&!['queued','running'].includes(row.status)&&task&&!['queued','running','lost'].includes(task.status))break;await new Promise(r=>setTimeout(r,25));
   }
   const ambiguous=['child_model_intent_committed','child_tool_intent_committed'].includes(phase);
   assert.equal(row.status,ambiguous?'unknown':'finished');assert.equal(task.status,ambiguous?'failed':'done');
   for(let i=0;i<300;i++){const db=new DatabaseSync(join(home,'sessions.sqlite'),{readOnly:true});let pending;try{pending=db.prepare("SELECT count(*) n FROM session_turns WHERE status IN ('queued','running')").get().n;}finally{db.close();}if(!pending)break;await new Promise(r=>setTimeout(r,25));}
   // The wake turn is queued a moment after the task is marked done (setImmediate in wakeReadyTasks), so "nothing
   // pending" can be true in between: wait for the answer itself (2026-11-18: 1 of 18 runs under load missed it).
   if(!ambiguous){const answered=saved=>saved.threads.find(t=>t.id===THREAD)?.turns.some(t=>t.events.some(e=>e.type==='answer'&&e.text==='The child result is retained.'));let saved;for(let i=0;i<300;i++){saved=await (await fetch(reopened+'threads')).json();if(answered(saved))break;await new Promise(r=>setTimeout(r,25));}assert.deepEqual(saved.errors,[]);assert.ok(answered(saved),'the parent receives the recovered result without an open browser');}
   assert.equal(sources(home),phase==='child_model_result_committed'?1:before,'a retained source result or ambiguous intent is never dispatched twice');
   assert.deepEqual(checkBackupReferences(home).problems,[]);
   const physical=readFileSync(join(home,'provider-calls.ndjson'),'utf8').trim().split('\n').map(JSON.parse).filter(c=>c.kind==='child');
   assert.equal(physical.length,phase==='child_model_intent_committed'?0:ambiguous?1:2,'saved child model replies are reused');
  }finally{if(first)await kill(first.child);if(restored)await kill(restored.child);rmSync(home,{recursive:true,force:true});}
 });
});

test('a fifth child is persisted while queued and starts once after restart frees its task slot',{timeout:40000},async()=>{
 const home=mkdtempSync(join(tmpdir(),'queued-child-crash-'));writeFileSync(join(home,'codex'),'#!/usr/bin/env node\n('+childProvider.toString()+')();\n',{mode:0o700});let first,restored;
 try{
  first=boot(home,'queued_child_received_committed',{RESEARCH_QUEUE_FIXTURE:'1',RESEARCH_FAKE_SOURCE_DELAY_MS:'5000'});const url=await first.url();
  const asked=fetch(url+'ask',{method:'POST',headers:{origin:new URL(url).origin,'content-type':'application/json'},body:JSON.stringify({thread_id:THREAD,message_id:'queue-once',provider:'codex',question:'Delegate an ETH book read to a child and collect its result.'})}).then(r=>r.text()).catch(()=>null);
  await first.wait(/__CRASH_CHECKPOINT__:queued_child_received_committed/);assert.equal(sources(home),4);
  const db=new DatabaseSync(join(home,'sessions.sqlite'),{readOnly:true});let queued;try{queued=db.prepare("SELECT t.* FROM session_turns t JOIN inbox i ON i.id=t.inbox_id WHERE i.body LIKE '%fifth queued%'").get();assert.equal(queued.started_at,null);}finally{db.close();}
  await kill(first.child);await asked;restored=boot(home,'');await restored.url();
  let row,task;for(let i=0;i<800;i++){
   const db=new DatabaseSync(join(home,'sessions.sqlite'),{readOnly:true}),tasks=new DatabaseSync(join(home,'async-tasks.sqlite'),{readOnly:true});
   try{row=db.prepare('SELECT status FROM session_turns WHERE id=?').get(queued.id);task=tasks.prepare('SELECT status FROM async_tasks WHERE id=?').get(queued.task_id);assert.equal(tasks.prepare("SELECT count(*) n FROM async_tasks WHERE kind='agent'").get().n,5);}finally{db.close();tasks.close();}
   if(row.status==='finished'&&task.status==='done')break;await new Promise(r=>setTimeout(r,25));
  }
  assert.equal(row.status,'finished');assert.equal(task.status,'done');assert.equal(sources(home),5,'four interrupted reads are not retried; the queued child makes its first read');assert.deepEqual(checkBackupReferences(home).problems,[]);
 }finally{if(first)await kill(first.child);if(restored)await kill(restored.child);rmSync(home,{recursive:true,force:true});}
});
