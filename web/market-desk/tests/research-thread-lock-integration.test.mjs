// A request that fails after it took the conversation's lock must release it (2026-11-09 review). The first request
// throws between the lock and the turn: a null history item on a new conversation fails while the history is seeded.
// If history items are ever validated before the lock, this needs another failure that happens after it.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdtempSync,rmSync,writeFileSync,chmodSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';

const dir=mkdtempSync(join(tmpdir(),'research-lock-')),bin=join(dir,'codex');
writeFileSync(bin,`#!/usr/bin/env node
const readline=require('readline');
readline.createInterface({input:process.stdin}).on('line',line=>{const m=JSON.parse(line),send=v=>console.log(JSON.stringify(v));if(m.id===1)send({id:1,result:{}});else if(m.id===2)send({id:2,result:{thread:{id:'fixture'}}});else if(m.id===3){send({method:'item/agentMessage/delta',params:{delta:JSON.stringify({content:'Nothing to report.',tool_calls:[]})}});send({method:'turn/completed',params:{turn:{status:'completed'}}})}});
`);chmodSync(bin,0o700);
const child=spawn(process.execPath,[process.env.RESEARCH_SERVER_SCRIPT||'research/local-workspace-server.mjs'],{cwd:new URL('..',import.meta.url),env:{...process.env,MARKET_DESK_HOME:dir,MARKET_DESK_RESEARCH_STORE:join(dir,'fixture.sqlite'),RESEARCH_CODEX_BIN:bin,RESEARCH_FLOW_SCREENER:'0',IRONFLOW_HIP4_RESEARCH_DATASET:''},stdio:['ignore','pipe','pipe']});
try{
 let url,output='';for await(const chunk of child.stdout){output+=chunk;url=output.match(/http:\/\/127\.0\.0\.1:\d+\/[a-f0-9]+\//)?.[0];if(url)break}assert.ok(url);
 const id='d407a306-cb3d-4726-bc7c-6572bb8b37cf',origin=new URL(url).origin,ask=body=>fetch(url+'ask',{method:'POST',headers:{origin,'content-type':'application/json'},body:JSON.stringify({thread_id:id,...body})});
 const failed=await ask({question:'Inspect markets',history:[null]});
 // Since the durable sessions of 2026-11-16 a failed turn answers 200 and reports the failure inside its stream.
 const first=(await failed.text()).trim().split('\n').map(JSON.parse),failure=first.find(e=>e.type==='error');assert.ok(failure&&first.at(-1).type==='done'&&first.at(-1).status==='failed','fixture: the first request fails');
 assert.doesNotMatch(failure.text,/in progress/,'fixture: the first request failed on its own, not on a lock');
 const next=await ask({question:'Inspect markets'}),body=await next.text();
 assert.equal(next.status,200,`the conversation takes a new request after a failed one: ${body.slice(0,200)}`);
 assert.ok(body.trim().split('\n').map(JSON.parse).some(e=>e.type==='done'),'and the turn runs to its end');
}finally{child.kill('SIGTERM');if(child.exitCode===null)await once(child,'exit');rmSync(dir,{recursive:true,force:true})}
