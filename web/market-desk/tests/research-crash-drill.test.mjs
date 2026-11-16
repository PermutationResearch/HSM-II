// SIGKILL the real private workspace at actual transaction boundaries, restart it against the same temporary
// home, and read the restored conversation. Fake provider and source only; no production PID or network access.
import test from 'node:test';import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';import {once} from 'node:events';
import {mkdtempSync,writeFileSync,readFileSync,existsSync,rmSync} from 'node:fs';
import {join} from 'node:path';import {tmpdir} from 'node:os';import {fileURLToPath} from 'node:url';
import {DatabaseSync} from 'node:sqlite';
import {checkBackupReferences} from '../research/research-backup-references.mjs';
const serverFile=fileURLToPath(new URL('../research/local-workspace-server.mjs',import.meta.url)),preload=fileURLToPath(new URL('./fixtures/research-crash-preload.mjs',import.meta.url));
const THREAD='d407a306-cb3d-4726-bc7c-6572bb8b37cf';
const phases=['inbox_committed','model_result_committed','tool_intent_committed','tool_result_committed','final_committed','question_committed','source_dispatched','source_returned','evidence_before_commit','evidence_committed','chat_tool_before_commit','chat_tool_committed','answer_committed','async_source_dispatched'];
const fakeProvider=`#!/usr/bin/env node
const readline=require('node:readline');readline.createInterface({input:process.stdin}).on('line',line=>{const m=JSON.parse(line),send=v=>console.log(JSON.stringify(v));if(m.id===1)send({id:1,result:{}});else if(m.id===2)send({id:2,result:{thread:{id:'crash-fixture'}}});else if(m.id===3){const done=m.params.input[0].text.includes('"role":"tool"');const answer=done?{content:'The recorded order book is retained above.',tool_calls:[]}:{content:'',tool_calls:[m.params.input[0].text.includes('Start a background read')?{name:'start_async_task',arguments_json:'{"tool":"get_polymarket_book","args":{"token_id":"123"}}'}:{name:'get_polymarket_book',arguments_json:'{"token_id":"123"}'}]};send({method:'item/agentMessage/delta',params:{delta:JSON.stringify(answer)}});send({method:'turn/completed',params:{turn:{status:'completed'}}})}});
`;
function boot(home,phase){const child=spawn(process.execPath,['--import',preload,serverFile],{env:{PATH:process.env.PATH,HOME:home,MARKET_DESK_HOME:home,RESEARCH_HOME:home,MARKET_DESK_RESEARCH_STORE:join(home,'harness.sqlite'),RESEARCH_CODEX_BIN:join(home,'codex'),RESEARCH_WORKSPACE_PORT:'0',NODE_TEST_CONTEXT:'crash-drill',RESEARCH_CRASH_PHASE:phase,RESEARCH_DREAM:'0',RESEARCH_FLOW_SCREENER:'0',RESEARCH_WARM_KALSHI:'0'},stdio:['ignore','pipe','pipe']});let output='',errors='';const waiters=[];
 child.stdout.on('data',chunk=>{output+=chunk;for(const fn of [...waiters])fn()});child.stderr.on('data',chunk=>{errors+=chunk});
 const waitFor=pattern=>new Promise((resolve,reject)=>{const timer=setTimeout(()=>{cleanup();reject(Error('Checkpoint timeout: '+pattern+'; '+errors.slice(-3000)))},15000),exit=()=>{cleanup();reject(Error('Workspace exited before '+pattern+': '+errors.slice(-3000)))},check=()=>{const match=output.match(pattern);if(match){cleanup();resolve(match)}};function cleanup(){clearTimeout(timer);child.off('exit',exit);const i=waiters.indexOf(check);if(i>=0)waiters.splice(i,1)}waiters.push(check);child.once('exit',exit);check()});
 return {child,waitFor,url:async()=>(await waitFor(/Research workspace: (http:\/\/127\.0\.0\.1:\d+\/[a-f0-9]+\/)/))[1]};}
async function kill(child){if(child.exitCode!==null||child.signalCode)return;const ended=once(child,'exit');child.kill('SIGKILL');await ended}
function dispatches(home){const path=join(home,'source-calls.ndjson');return existsSync(path)?readFileSync(path,'utf8').trim().split('\n').map(JSON.parse).filter(r=>r.event==='dispatch').length:0}
test('real workspace crash drill: checkpoints resume, ambiguous calls never repeat, and references survive',{timeout:180000},async t=>{
 for(const phase of phases)await t.test(phase,async()=>{const home=mkdtempSync(join(tmpdir(),'research-crash-drill-'));writeFileSync(join(home,'codex'),fakeProvider,{mode:0o700});let running,restored;const request=new AbortController();try{
  running=boot(home,phase);const url=await running.url(),origin=new URL(url).origin;
  const asked=fetch(url+'ask',{method:'POST',headers:{origin,'content-type':'application/json'},body:JSON.stringify({thread_id:THREAD,provider:'codex',question:phase==='async_source_dispatched'?'Start a background read of the Polymarket order book for outcome token 123.':'Read the order book for Polymarket outcome token 123 and summarize the recorded bid and ask.'}),signal:request.signal}).then(r=>r.text()).catch(()=>null);
  await running.waitFor(new RegExp('__CRASH_CHECKPOINT__:'+phase));await kill(running.child);request.abort();await asked;const before=dispatches(home);assert.equal(before,['question_committed','inbox_committed','model_result_committed','tool_intent_committed'].includes(phase)?0:1);
  restored=boot(home,'');const reopened=await restored.url();
  let status;for(let i=0;i<150;i++){const d=new DatabaseSync(join(home,'sessions.sqlite'),{readOnly:true});try{status=d.prepare('SELECT status FROM session_turns ORDER BY rowid LIMIT 1').get()?.status}finally{d.close()}if(!['queued','running'].includes(status))break;await new Promise(r=>setTimeout(r,50));}
  const resumable=['inbox_committed','model_result_committed','tool_result_committed','final_committed','question_committed','chat_tool_before_commit','chat_tool_committed','answer_committed'].includes(phase);assert.equal(status,resumable?'finished':'unknown',phase);
  const response=await fetch(reopened+'threads'),data=await response.json();assert.deepEqual(data.errors,[]);const chat=data.threads.find(c=>c.id===THREAD);assert.ok(chat,'committed question survives');const events=chat.turns.at(-1).events;
  if(resumable)assert.ok(events.some(e=>e.type==='answer'),'safe checkpoints resume to a saved answer');else if(phase!=='async_source_dispatched')assert.ok(events.some(e=>e.type==='error'&&/interrupted/.test(e.text)),'ambiguous turn remains explicitly interrupted');
  assert.equal(dispatches(home),['question_committed','inbox_committed','model_result_committed'].includes(phase)?1:before,'only an intent never dispatched may start on recovery; ambiguous calls never repeat');const refs=checkBackupReferences(home);assert.deepEqual(refs.problems,[]);
  const evidence=new DatabaseSync(join(home,'evidence.sqlite'),{readOnly:true});try{
   const rows=evidence.prepare('SELECT tool,body FROM evidence').all();
   const expected=resumable?2:phase==='evidence_committed'?1:0;assert.equal(rows.length,expected,'evidence and journal receipts survive only committed writes');
   for(const row of rows){const payload=JSON.parse(row.body),book=row.tool==='durable_tool_result'?payload.result.result.structuredContent:payload;assert.equal(book.best_bid,0.2);assert.equal(book.best_ask,0.3);}
  }finally{evidence.close()}
  if(phase==='async_source_dispatched'){const tasks=new DatabaseSync(join(home,'async-tasks.sqlite'),{readOnly:true});try{assert.deepEqual(tasks.prepare('SELECT status FROM async_tasks').all().map(t=>t.status),['lost'],'in-flight task becomes lost and is not silently rerun')}finally{tasks.close()}}
  const db=new DatabaseSync(join(home,'research-chats',THREAD+'.sqlite'),{readOnly:true});try{const count=db.prepare("SELECT count(*) n FROM messages WHERE kind='tool'").get().n;assert.equal(count,resumable?1:0,'a safe replay projects its tool row exactly once');assert.equal(db.prepare("SELECT count(*) n FROM messages WHERE kind='user' AND text NOT LIKE 'Background task %'").get().n,1,'the original user message is never duplicated')}finally{db.close()}
 }finally{request.abort();if(running)await kill(running.child);if(restored)await kill(restored.child);rmSync(home,{recursive:true,force:true})}});
});
