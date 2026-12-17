import {test} from 'node:test';
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdtempSync,writeFileSync,readFileSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {childProvider} from './fixtures/research-child-provider.mjs';
import {backupResearch,verifyResearchBackup,researchFiles} from '../research/research-backup.mjs';
import {checkBackupReferences} from '../research/research-backup-references.mjs';
const THREAD='ff306624-f07e-44fa-98de-b2a5deae9946';
test('a real child has a bounded tool manifest, retained receipts and aggregate parent/child usage',{timeout:30000},async()=>{
 const home=mkdtempSync(join(tmpdir(),'research-child-session-'));
 writeFileSync(join(home,'codex'),'#!/usr/bin/env node\n('+childProvider.toString()+')();\n',{mode:0o700});
 const child=spawn(process.execPath,['--import',new URL('./fixtures/research-crash-preload.mjs',import.meta.url).href,new URL('../research/local-workspace-server.mjs',import.meta.url).pathname],{env:{PATH:process.env.PATH,HOME:home,MARKET_DESK_HOME:home,RESEARCH_HOME:home,MARKET_DESK_RESEARCH_STORE:join(home,'harness.sqlite'),RESEARCH_CODEX_BIN:join(home,'codex'),RESEARCH_WORKSPACE_PORT:'0',NODE_TEST_CONTEXT:'child-session',RESEARCH_MEMORY_WAIT_MS:'1',RESEARCH_FAKE_SOURCE_DELAY_MS:'200'},stdio:['ignore','pipe','pipe']});
 let stderr='';child.stderr.on('data',b=>stderr+=b);
 try{
  let url,output='';for await(const b of child.stdout){output+=b;url=output.match(/http:\/\/127\.0\.0\.1:\d+\/[a-f0-9]+\//)?.[0];if(url)break;}assert.ok(url,stderr.slice(-1000));
  const headers={origin:new URL(url).origin,'content-type':'application/json'};
  const response=await fetch(url+'ask',{method:'POST',headers,body:JSON.stringify({thread_id:THREAD,message_id:'parent-once',provider:'codex',question:'Delegate an ETH book read to a child and collect its result.'})});
  const events=(await response.text()).trim().split('\n').map(JSON.parse);assert.ok(events.some(e=>e.type==='done'),JSON.stringify(events));
  const parentId=events.find(e=>e.type==='session').turn_id;
  let usage;for(let i=0;i<200;i++){usage=await (await fetch(url+'session-usage',{method:'POST',headers,body:JSON.stringify({thread_id:THREAD,turn_id:parentId})})).json();if(usage.turns?.length===2&&usage.turns.every(t=>t.status==='finished')&&usage.totals.input_tokens!==null)break;await new Promise(r=>setTimeout(r,25));}
  assert.equal(usage.turns.length,2,JSON.stringify(usage));assert.deepEqual(usage.turns.map(t=>t.status),['finished','finished'],JSON.stringify(usage));
  const db=new DatabaseSync(join(home,'sessions.sqlite'),{readOnly:true});let body;
  try{body=JSON.parse(db.prepare('SELECT i.body FROM inbox i JOIN session_turns t ON i.id=t.inbox_id WHERE t.parent_turn_id=?').get(parentId).body);}finally{db.close();}
  assert.ok(body.tools.some(t=>t.name==='get_polymarket_book'&&/^[0-9a-f]{64}$/.test(t.sha256)));assert.ok(!body.tools.some(t=>t.name==='start_async_task'));
  const tasks=new DatabaseSync(join(home,'async-tasks.sqlite'),{readOnly:true});try{assert.equal(tasks.prepare('SELECT status FROM async_tasks').get().status,'done');}finally{tasks.close();}
  const physical=readFileSync(join(home,'provider-calls.ndjson'),'utf8').trim().split('\n').map(JSON.parse).filter(c=>c.kind!=='memory');
  assert.equal(usage.totals.input_tokens,physical.reduce((n,c)=>n+c.input_tokens,0));assert.equal(usage.calls.length,physical.length);assert.ok(usage.calls.some(c=>c.turn_id!==parentId));
  assert.equal(usage.totals.cache_write_input_tokens,null,'unreported usage is not guessed');
  const sources=readFileSync(join(home,'source-calls.ndjson'),'utf8').trim().split('\n').map(JSON.parse);assert.equal(sources.filter(c=>c.event==='dispatch').length,1);
  const inventory=researchFiles(home).map(([name])=>name);assert.ok(inventory.indexOf('sessions.sqlite')<inventory.indexOf('async-tasks.sqlite'));assert.ok(inventory.indexOf('async-tasks.sqlite')<inventory.indexOf('evidence.sqlite'));
  const made=backupResearch({home,backupRoot:join(home,'fixture-backups'),freeBytes:()=>1e12});assert.equal(made.status,'ok');
  const restored=await verifyResearchBackup({dir:made.dir});assert.equal(restored.status,'restored',JSON.stringify(restored));assert.ok(restored.references.child_references>0);assert.ok(restored.references.writebacks_checked>=2,'restoration verifies the parent and child write-back receipts');
  const saved=new DatabaseSync(join(made.dir,'sessions.sqlite'),{readOnly:true});let receipt;try{receipt=JSON.parse(saved.prepare("SELECT value FROM session_steps WHERE key='child-result'").get().value).receipts[0];}finally{saved.close();}
  const copiedEvidence=new DatabaseSync(join(made.dir,'evidence.sqlite'));try{copiedEvidence.prepare('DELETE FROM evidence WHERE id=?').run(receipt.evidence_id);}finally{copiedEvidence.close();}
  assert.ok(checkBackupReferences(made.dir).problems.some(p=>p.startsWith('child ')&&p.includes('missing evidence')),'restore checks inspect the child receipt itself');assert.deepEqual(checkBackupReferences(home).problems,[],'fault injection touched only the copied fixture');
 }finally{
  if(child.exitCode===null&&child.signalCode===null){const ended=once(child,'exit');child.kill('SIGTERM');await ended;}
  rmSync(home,{recursive:true,force:true});
 }
});
