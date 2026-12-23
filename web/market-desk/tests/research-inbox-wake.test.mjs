// A result lands after the HTTP turn closes. The server consumes it without an open browser.
import {test} from 'node:test';
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdtempSync,writeFileSync,readFileSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
const THREAD='a2ad7923-f59e-47ba-93fd-3c49c129f5da';
function provider(){
 const readline=require('node:readline');readline.createInterface({input:process.stdin}).on('line',line=>{
  const m=JSON.parse(line),send=v=>console.log(JSON.stringify(v));
  if(m.id===1)send({id:1,result:{}});
  else if(m.id===2)send({id:2,result:{thread:{id:'fixture'},model:'fixed-model'}});
  else if(m.id===3){
   const text=m.params.input[0].text,wake=/"role":"user","content":"Background task task_/.test(text),done=text.includes('"role":"tool"'),id=/task_[0-9a-f]{12}/.exec(text)?.[0];
   const answer=done?{content:wake?'The background result is retained.':'The background read is queued.',tool_calls:[]}:{content:'',tool_calls:[wake?{name:'check_async_task',arguments_json:JSON.stringify({task_id:id})}:{name:'start_async_task',arguments_json:JSON.stringify({tool:'get_polymarket_book',args:{token_id:'123'}})}]};
   send({method:'thread/tokenUsage/updated',params:{tokenUsage:{last:{inputTokens:100,cachedInputTokens:50,outputTokens:20},modelContextWindow:1000}}});
   send({method:'item/agentMessage/delta',params:{delta:JSON.stringify(answer)}});
   send({method:'turn/completed',params:{turn:{status:'completed'}}});
  }
 });
}
test('a finished task wakes its closed conversation from the inbox without another source request',{timeout:30000},async()=>{
 const home=mkdtempSync(join(tmpdir(),'research-inbox-wake-'));
 writeFileSync(join(home,'codex'),'#!/usr/bin/env node\n('+provider.toString()+')();\n',{mode:0o700});
 const child=spawn(process.execPath,['--import',new URL('./fixtures/research-crash-preload.mjs',import.meta.url).href,new URL('../research/local-workspace-server.mjs',import.meta.url).pathname],{env:{PATH:process.env.PATH,HOME:home,MARKET_DESK_HOME:home,RESEARCH_HOME:home,MARKET_DESK_RESEARCH_STORE:join(home,'harness.sqlite'),RESEARCH_CODEX_BIN:join(home,'codex'),RESEARCH_WORKSPACE_PORT:'0',NODE_TEST_CONTEXT:'inbox-wake',RESEARCH_MEMORY_WAIT_MS:'1',RESEARCH_FAKE_SOURCE_DELAY_MS:'1500'},stdio:['ignore','pipe','pipe']});
 let stderr='';child.stderr.on('data',b=>stderr+=b);
 try{
  let url,output='';for await(const b of child.stdout){output+=b;url=output.match(/http:\/\/127\.0\.0\.1:\d+\/[a-f0-9]+\//)?.[0];if(url)break;}assert.ok(url,stderr.slice(-1000));
  const res=await fetch(url+'ask',{method:'POST',headers:{origin:new URL(url).origin,'content-type':'application/json'},body:JSON.stringify({thread_id:THREAD,message_id:'start-once',provider:'codex',question:'Start a background read of the Polymarket order book for token 123.'})});
  const events=(await res.text()).trim().split('\n').map(JSON.parse);assert.ok(events.some(e=>e.type==='done'),JSON.stringify(events));
  let rows;for(let i=0;i<200;i++){
   const db=new DatabaseSync(join(home,'sessions.sqlite'),{readOnly:true});try{rows=db.prepare('SELECT status FROM session_turns ORDER BY rowid').all();}finally{db.close();}
   if(rows.length===2&&rows.every(r=>r.status==='finished'))break;await new Promise(r=>setTimeout(r,25));
  }
  assert.deepEqual(rows.map(r=>r.status),['finished','finished'],stderr.slice(-1000));
  const calls=readFileSync(join(home,'source-calls.ndjson'),'utf8').trim().split('\n').map(JSON.parse);assert.equal(calls.filter(c=>c.event==='dispatch').length,1);
  const chats=await (await fetch(url+'threads')).json();assert.deepEqual(chats.errors,[]);const turns=chats.threads.find(c=>c.id===THREAD).turns;assert.equal(turns.length,2);assert.ok(turns[1].events.some(e=>e.type==='answer'&&e.text==='The background result is retained.'));
 }finally{
  if(child.exitCode===null&&child.signalCode===null){const ended=once(child,'exit');child.kill('SIGTERM');await ended;}
  rmSync(home,{recursive:true,force:true});
 }
});
