import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,rmSync,writeFileSync,chmodSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {DatabaseSync} from 'node:sqlite';
import {chromium} from '../../company-console/node_modules/playwright/index.mjs';
import {createResearchJobs} from '../research-jobs.mjs';
import {researchTools} from '../research-mcp.mjs';

test('watch zone study survives a workspace restart and replays in a fresh browser',async()=>{
 const home=mkdtempSync(join(tmpdir(),'watch-journal-')),dbPath=join(home,'research.sqlite'),bin=join(home,'codex'),thread_id='b1504cdd-152e-4544-90ef-fad4f0fc516a';let child,browser,jobs;
 try{
  const now=Math.floor(Date.now()/1000);jobs=createResearchJobs({dbPath,storePath:join(home,'unused')});const watch=jobs.createPolymarketWatch({token_id:'123',name:'Fixture',threshold:.5,op:'>'});
  const db=new DatabaseSync(dbPath);db.prepare('update polymarket_watches set frozen_at=? where id=?').run(now-19000,watch.id);db.close();
  for(let i=0;i<60;i++){const bid=.2+(i%5)*.02;jobs.recordPolymarketBook(watch.id,{kind:'polymarket_book',token_id:'123',observed_at:now-18000+i*300,best_bid:bid,best_ask:bid+.02})}
  const entity=`123:watch:${watch.id}:segment:1`,research=researchTools(jobs,{}).find(tool=>tool.name==='research_polymarket_watch');const series=await research.handler({id:watch.id,action:'series',request_json:JSON.stringify({entity,evaluated_at:now})});jobs.close();jobs=null;
  writeFileSync(bin,`#!/usr/bin/env node\nlet b='';process.stdin.on('data',c=>{b+=c;let i;while((i=b.indexOf('\\n'))>=0){const m=JSON.parse(b.slice(0,i));b=b.slice(i+1);if(m.id===1)console.log(JSON.stringify({id:1,result:{}}));if(m.id===2)console.log(JSON.stringify({id:2,result:{thread:{id:'fixture'}}}));if(m.id===3){console.log(JSON.stringify({method:'item/agentMessage/delta',params:{delta:JSON.stringify({content:'Ready.',tool_calls:[]})}}));console.log(JSON.stringify({method:'turn/completed',params:{turn:{status:'completed'}}}));}}});\n`);chmodSync(bin,0o700);
  async function start(){child=spawn(process.execPath,['research/local-workspace-server.mjs'],{cwd:new URL('..',import.meta.url),env:{...process.env,RESEARCH_CODEX_BIN:bin,MARKET_DESK_HOME:home,MARKET_DESK_RESEARCH_STORE:join(home,'harness.sqlite'),RESEARCH_WORKSPACE_PORT:'0',IRONFLOW_HIP4_RESEARCH_DATASET:''},stdio:['ignore','pipe','pipe']});return await new Promise((resolve,reject)=>{let out='',err='';const timer=setTimeout(()=>reject(Error(`Server did not start: ${err}`)),15000);child.on('error',reject);child.stderr.on('data',c=>{err+=c});child.stdout.on('data',c=>{out+=c;const m=out.match(/Research workspace: (http:\/\/[^\s]+)/);if(m){clearTimeout(timer);resolve(m[1])}});child.on('exit',code=>{clearTimeout(timer);if(code)reject(Error(`Server exited ${code}: ${err}`))})})}
  async function stop(){if(child?.exitCode===null){child.kill('SIGTERM');await once(child,'exit')}child=null}
  let url=await start();const post=(path,body)=>fetch(new URL(path,url),{method:'POST',headers:{origin:new URL(url).origin,'content-type':'application/json'},body:JSON.stringify(body)});
  const ask=await post('ask',{thread_id,question:'Inspect a recorded outcome book',provider:'codex'});assert.equal(ask.status,200);assert.match(await ask.text(),/"type":"done"/);
  const request={source:{watch_id:watch.id},features:[{id:'midpoint'},{id:'spread'}],split:now-6000,evaluated_at:now,target:{kind:'time_zones',entity,intervals:[{start:now-18000,end:now-17100}]},expected_source_sha256:series.source.sha256};
  const reject=await post('save-label-study',{thread_id,product:'polymarket_watch',question:'Changed source',request_json:JSON.stringify({...request,expected_source_sha256:'0'.repeat(64)})});assert.notEqual(reject.status,200);
  const response=await post('save-label-study',{thread_id,product:'polymarket_watch',question:'Marked watch zones',request_json:JSON.stringify(request)}),saved=await response.json();assert.equal(response.status,200,JSON.stringify(saved));assert.equal(saved.journaled,true);assert.equal(saved.result.target.entity,entity);assert.ok(saved.result.train.marked_outcomes.samples>0);
  await stop();url=await start();const threads=await (await fetch(new URL('threads',url))).json(),turns=threads.threads.find(t=>t.id===thread_id).turns;assert.ok(!turns.some(t=>t.question==='Changed source'));assert.equal(turns.flatMap(t=>t.events).find(e=>e.name==='save_label_experiment')?.data.id,saved.id);
  const replay=await (await post('replay-label-experiment',{id:saved.id})).json();assert.equal(replay.results_match,true);assert.equal(replay.engine_match,true);
  browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_BIN||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});const context=await browser.newContext({viewport:{width:390,height:844}}),page=await context.newPage();await page.addInitScript(()=>{window.__initialStorageLength=localStorage.length});await page.goto(url);assert.equal(await page.evaluate(()=>window.__initialStorageLength),0);await page.getByRole('button',{name:'Show sidebar'}).click();await page.getByRole('button',{name:'Inspect a recorded outcome book'}).click();await page.getByText('Marked vs unmarked outcomes',{exact:true}).waitFor();await page.getByRole('button',{name:'Replay label study'}).click();await page.getByText('Result matches · Calculation version matches',{exact:true}).waitFor({timeout:4000});await context.close();
 }finally{jobs?.close();await browser?.close();if(child?.exitCode===null){child.kill('SIGTERM');await once(child,'exit')}rmSync(home,{recursive:true,force:true})}
});
