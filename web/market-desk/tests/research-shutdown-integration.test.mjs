// Stopping the workspace mid-answer (live, 2026-11-12): a restart while a question ran ended it with "Research could
// not complete: Memory is closed." — stop() closed the chat memory under the running turn. Stopping now refuses new
// work, ends running answers with a reason the reader can act on, and closes the stores after they settle.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdtempSync,rmSync,writeFileSync,chmodSync,existsSync,readFileSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';

const dir=mkdtempSync(join(tmpdir(),'research-shutdown-')),bin=join(dir,'codex'),marker=join(dir,'started');
writeFileSync(bin,`#!/usr/bin/env node
const fs=require('fs'),readline=require('readline');process.on('SIGTERM',()=>process.exit(0));
readline.createInterface({input:process.stdin}).on('line',line=>{const m=JSON.parse(line);if(m.id===1)console.log(JSON.stringify({id:1,result:{}}));if(m.id===2)console.log(JSON.stringify({id:2,result:{thread:{id:'fixture'}}}));if(m.id===3)fs.writeFileSync(process.env.RESEARCH_STARTED,String(process.pid))});
`);chmodSync(bin,0o700);
const child=spawn(process.execPath,['research/local-workspace-server.mjs'],{cwd:new URL('..',import.meta.url),env:{...process.env,MARKET_DESK_HOME:dir,MARKET_DESK_RESEARCH_STORE:join(dir,'fixture.sqlite'),RESEARCH_CODEX_BIN:bin,RESEARCH_STARTED:marker,IRONFLOW_HIP4_RESEARCH_DATASET:'',RESEARCH_WORKSPACE_PORT:'0',RESEARCH_METRICS_PORT:''},stdio:['ignore','pipe','pipe']});
let stderr='';child.stderr.on('data',c=>stderr+=c);
async function waitFor(check){for(let i=0;i<200;i++){if(await check())return;await new Promise(r=>setTimeout(r,50))}throw Error('Timed out')}
try{
  let url,output='';for await(const chunk of child.stdout){output+=chunk;url=output.match(/http:\/\/127\.0\.0\.1:\d+\/[a-f0-9]+\//)?.[0];if(url)break}assert.ok(url);
  const origin=new URL(url).origin,response=await fetch(url+'ask',{method:'POST',headers:{origin,'content-type':'application/json'},body:JSON.stringify({thread_id:'5d0c3a7e-1b2f-4c8d-9e6a-0f1b2c3d4e5f',question:'Inspect markets'})});
  assert.equal(response.status,200);
  const body=response.text();await waitFor(()=>existsSync(marker));
  child.kill('SIGTERM');
  const events=(await body).trim().split('\n').filter(Boolean).map(l=>JSON.parse(l));
  const error=events.find(e=>e.type==='error')?.text??'';
  assert.doesNotMatch(error,/Memory is closed/,'the store is not closed under a running answer');
  assert.match(error,/restarting/i,`the reader is told why: ${error}`);
  if(child.exitCode===null)await once(child,'exit');
  assert.doesNotMatch(stderr,/Memory is closed|Unhandled/,stderr.slice(-400));
  console.log('research shutdown integration: ok');
}finally{if(existsSync(marker)){try{process.kill(Number(readFileSync(marker,'utf8')),'SIGTERM')}catch{}}if(child.exitCode===null){child.kill('SIGKILL');await once(child,'exit')}rmSync(dir,{recursive:true,force:true})}
