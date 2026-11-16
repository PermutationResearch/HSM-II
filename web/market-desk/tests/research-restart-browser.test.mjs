// SIGKILL only the temporary workspace process. Chromium keeps its accepted turn and reconnects to the same URL.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdtempSync,writeFileSync,readFileSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';
function provider(){
 const readline=require('node:readline');readline.createInterface({input:process.stdin}).on('line',line=>{
  const m=JSON.parse(line),send=value=>console.log(JSON.stringify(value));
  if(m.id===1)send({id:1,result:{}});
  else if(m.id===2)send({id:2,result:{thread:{id:'restart-fixture'}}});
  else if(m.id===3){const done=m.params.input[0].text.includes('"role":"tool"');const answer=done?{content:'The recorded order book is retained above.',tool_calls:[]}:{content:'',tool_calls:[{name:'get_polymarket_book',arguments_json:'{"token_id":"123"}'}]};send({method:'item/agentMessage/delta',params:{delta:JSON.stringify(answer)}});send({method:'turn/completed',params:{turn:{status:'completed'}}})}
 });
}
function boot(home,phase,port=0){
 const child=spawn(process.execPath,['--import',new URL('./fixtures/research-crash-preload.mjs',import.meta.url).href,new URL('../research/local-workspace-server.mjs',import.meta.url).pathname],{env:{PATH:process.env.PATH,HOME:home,RESEARCH_HOME:home,MARKET_DESK_HOME:home,MARKET_DESK_RESEARCH_STORE:join(home,'harness.sqlite'),RESEARCH_CODEX_BIN:join(home,'codex'),RESEARCH_WORKSPACE_PORT:String(port),RESEARCH_CRASH_PHASE:phase,RESEARCH_MEMORY_WAIT_MS:'1',NODE_TEST_CONTEXT:'restart-browser',RESEARCH_DREAM:'0',RESEARCH_FLOW_SCREENER:'0',RESEARCH_WARM_KALSHI:'0'},stdio:['ignore','pipe','pipe']});
 let output='',error='';const listeners=new Set();child.stdout.on('data',b=>{output+=b;for(const check of listeners)check()});child.stderr.on('data',b=>error+=b);
 const wait=pattern=>new Promise((resolve,reject)=>{const timeout=setTimeout(()=>finish(Error('Workspace checkpoint timeout: '+pattern+' '+error.slice(-1000))),15000),exited=()=>finish(Error('Workspace exited: '+error.slice(-1000))),check=()=>{const match=output.match(pattern);if(match)finish(null,match)};function finish(e,value){clearTimeout(timeout);listeners.delete(check);child.off('exit',exited);e?reject(e):resolve(value)}listeners.add(check);child.once('exit',exited);check()});
 return {child,wait,url:async()=>(await wait(/Research workspace: (http:\/\/127\.0\.0\.1:\d+\/[a-f0-9]+\/)/))[1]};
}
async function kill(child){if(child.exitCode!==null||child.signalCode)return;const ended=once(child,'exit');child.kill('SIGKILL');await ended}
let browser;
try{
 browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
 for(const phase of ['tool_result_committed','source_dispatched']){
  const home=mkdtempSync(join(tmpdir(),'research-browser-restart-'));writeFileSync(join(home,'codex'),'#!/usr/bin/env node\n('+provider.toString()+')();\n',{mode:0o700});let first,restored,context;
  try{
   first=boot(home,phase);const url=await first.url();context=await browser.newContext();const page=await context.newPage(),asks=[],attachments=[];
   page.on('request',request=>{if(request.url()===url+'ask')asks.push(request.postDataJSON());if(request.url()===url+'session-stream')attachments.push(request.postDataJSON())});
   await page.goto(url);await page.getByLabel('Research question').fill('Read the order book for Polymarket outcome token 123 and summarize the recorded bid and ask.');await page.getByRole('button',{name:'Send',exact:true}).click();
   await first.wait(new RegExp('__CRASH_CHECKPOINT__:'+phase));await page.waitForFunction(()=>JSON.parse(localStorage.getItem('research-chat-v1')||'[]').some(c=>c.turns.some(t=>t.session?.turn_id)));
   await kill(first.child);restored=boot(home,'',new URL(url).port);assert.equal(await restored.url(),url);
   await page.waitForFunction(()=>!document.querySelector('#send').hidden,{timeout:15000});
   assert.equal(asks.length,1,'a restarted accepted turn uses session-stream rather than a new question');assert.ok(attachments.length>0);assert.ok(attachments.every(a=>a.turn_id===attachments[0].turn_id));
   const turns=await page.evaluate(()=>JSON.parse(localStorage.getItem('research-chat-v1')).flatMap(c=>c.turns)),turn=turns.at(-1),expected=phase==='tool_result_committed'?'finished':'unknown';
   assert.equal(turn.completion.status,expected);assert.match(turn.completion.writeback_id,/^wb_[0-9a-f]{64}$/);assert.equal(turn.session.status,expected);
   if(expected==='finished'){
    // The answer's reveal can finish after the transport completion makes Send available.
    const answer=page.getByText('The recorded order book is retained above.',{exact:true});
    await answer.waitFor({state:'visible',timeout:15000});assert.equal(await answer.count(),1);
    assert.equal(turn.events.filter(e=>e.type==='answer').length,1);
   }
   else assert.ok(turn.events.some(e=>e.type==='error'&&/unknown|not re-run/i.test(e.text)));
   const calls=readFileSync(join(home,'source-calls.ndjson'),'utf8').trim().split('\n').map(JSON.parse);assert.equal(calls.filter(c=>c.event==='dispatch').length,1,'no source read repeats after SIGKILL');
   const db=new DatabaseSync(join(home,'sessions.sqlite'),{readOnly:true});try{assert.equal(db.prepare('SELECT count(*) n FROM inbox').get().n,1);assert.equal(db.prepare('SELECT count(*) n FROM session_writebacks').get().n,1)}finally{db.close()}
  }finally{await context?.close();if(first)await kill(first.child);if(restored)await kill(restored.child);rmSync(home,{recursive:true,force:true})}
 }
 console.log('Research restart browser: safe replay and unknown outcomes reconnect without duplicate questions or source calls');
}finally{await browser?.close()}
