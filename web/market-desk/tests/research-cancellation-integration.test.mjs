import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdtempSync,rmSync,writeFileSync,chmodSync,existsSync,readFileSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';

const dir=mkdtempSync(join(tmpdir(),'research-cancel-')),bin=join(dir,'codex'),marker=join(dir,'started'),stopped=join(dir,'stopped');
writeFileSync(bin,`#!/usr/bin/env node
const fs=require('fs'),readline=require('readline');process.on('SIGTERM',()=>{fs.writeFileSync(process.env.RESEARCH_STOPPED,'yes');process.exit(0)});
readline.createInterface({input:process.stdin}).on('line',line=>{const m=JSON.parse(line);if(m.id===1)console.log(JSON.stringify({id:1,result:{}}));if(m.id===2)console.log(JSON.stringify({id:2,result:{thread:{id:'fixture'}}}));if(m.id===3)fs.writeFileSync(process.env.RESEARCH_STARTED,String(process.pid))});
`);chmodSync(bin,0o700);
const child=spawn(process.execPath,[process.env.RESEARCH_SERVER_SCRIPT||'research/local-workspace-server.mjs'],{cwd:new URL('..',import.meta.url),env:{...process.env,MARKET_DESK_HOME:dir,MARKET_DESK_RESEARCH_STORE:join(dir,'fixture.sqlite'),RESEARCH_CODEX_BIN:bin,RESEARCH_STARTED:marker,RESEARCH_STOPPED:stopped,IRONFLOW_HIP4_RESEARCH_DATASET:''},stdio:['ignore','pipe','pipe']});
async function waitFor(check){for(let i=0;i<100;i++){if(await check())return;await new Promise(resolve=>setTimeout(resolve,50))}throw Error('Timed out waiting for cancellation')}
try{
 let url,output='';for await(const chunk of child.stdout){output+=chunk;url=output.match(/http:\/\/127\.0\.0\.1:\d+\/[a-f0-9]+\//)?.[0];if(url)break}assert.ok(url);
 const id='c407a306-cb3d-4726-bc7c-6572bb8b37cf',controller=new AbortController(),origin=new URL(url).origin;
 const response=await fetch(url+'ask',{method:'POST',headers:{origin,'content-type':'application/json'},body:JSON.stringify({thread_id:id,question:'Inspect markets'}),signal:controller.signal});assert.equal(response.status,200);
 // Since the durable sessions of 2026-11-16 closing the request only detaches the reader; a turn is cancelled by asking.
 const reader=response.body.getReader();const first=JSON.parse(new TextDecoder().decode((await reader.read()).value).split('\n')[0]);assert.equal(first.type,'session');
 await waitFor(()=>existsSync(marker));const cancelled=await fetch(url+'session-cancel',{method:'POST',headers:{origin,'content-type':'application/json'},body:JSON.stringify({thread_id:id,turn_id:first.turn_id})});assert.equal(cancelled.status,200);controller.abort();await waitFor(()=>existsSync(stopped));
 let chat;await waitFor(async()=>{const result=await (await fetch(url+'threads')).json();chat=result.threads.find(t=>t.id===id);return chat?.turns.at(-1).events.some(e=>e.type==='error'&&/cancelled/i.test(e.text))});
 assert.ok(!chat.turns.at(-1).events.some(e=>e.type==='answer'),'interrupted turn has no final answer');
}finally{if(existsSync(marker)){try{process.kill(Number(readFileSync(marker,'utf8')),'SIGTERM')}catch{}}child.kill('SIGTERM');if(child.exitCode===null)await once(child,'exit');rmSync(dir,{recursive:true,force:true})}
