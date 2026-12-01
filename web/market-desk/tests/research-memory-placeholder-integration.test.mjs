// A turn does not wait forever on chat-memory summaries (2026-11-11). The server used to wait up to 120 s for every
// summary, and the chat memory cut a line for good after two quick failures. Now a turn waits RESEARCH_MEMORY_WAIT_MS
// (25 s by default; 1.5 s here), then reads the view with unbuilt lines as placeholders, and no line is cut.
// The fake Codex never answers a summary request and answers research steps at once.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdtempSync,rmSync,writeFileSync,chmodSync,readFileSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {DatabaseSync} from 'node:sqlite';

const dir=mkdtempSync(join(tmpdir(),'research-memory-placeholder-')),bin=join(dir,'codex'),requests=join(dir,'requests.log');
writeFileSync(bin,`#!/usr/bin/env node
const fs=require('fs'),readline=require('readline');
readline.createInterface({input:process.stdin}).on('line',line=>{const m=JSON.parse(line),send=v=>console.log(JSON.stringify(v));if(m.id===1)send({id:1,result:{}});else if(m.id===2)send({id:2,result:{thread:{id:'fixture'},model:'fixture-model'}});else if(m.id===3){
 if(/You write the memory of|for a memory compressor/.test(line))return;
 fs.appendFileSync(process.env.TEST_REQUESTS,line+'\\n');send({method:'item/agentMessage/delta',params:{delta:JSON.stringify({content:'Funding looks ordinary on most markets.',tool_calls:[]})}});send({method:'turn/completed',params:{turn:{status:'completed'}}})}});
`);chmodSync(bin,0o700);
const thread='7b2e1d3f-4c5a-4b6e-9f70-1a2b3c4d5e6f';
const child=spawn(process.execPath,[process.env.RESEARCH_SERVER_SCRIPT||'research/local-workspace-server.mjs'],{cwd:new URL('..',import.meta.url),env:{...process.env,MARKET_DESK_HOME:dir,MARKET_DESK_RESEARCH_STORE:join(dir,'fixture.sqlite'),RESEARCH_CODEX_BIN:bin,RESEARCH_LOOP_PROVIDER:'codex',RESEARCH_MEMORY_PROVIDER:'',RESEARCH_MEMORY_WAIT_MS:'1500',TEST_REQUESTS:requests,RESEARCH_FLOW_SCREENER:'0',IRONFLOW_HIP4_RESEARCH_DATASET:''},stdio:['ignore','pipe','pipe']});
try{
 let url,output='';for await(const chunk of child.stdout){output+=chunk;url=output.match(/http:\/\/127\.0\.0\.1:\d+\/[a-f0-9]+\//)?.[0];if(url)break}assert.ok(url);
 const origin=new URL(url).origin,ask=async question=>{const r=await fetch(url+'ask',{method:'POST',headers:{origin,'content-type':'application/json'},body:JSON.stringify({thread_id:thread,provider:'codex',question}),signal:AbortSignal.timeout(20000)}),body=await r.text();assert.equal(r.status,200,body.slice(0,200));const events=body.trim().split('\n').map(JSON.parse);assert.ok(events.some(e=>e.type==='done'),`the turn ran to its end: ${body.slice(-300)}`);return events};
 await ask(`is funding crazy anywhere on hyperliquid ${'and on which markets exactly '.repeat(30)}`);
 const before=readFileSync(requests,'utf8').split('\n').filter(Boolean).length,started=Date.now();
 const events=await ask('why is the most negative one so negative');
 assert.ok(Date.now()-started<15000,'the follow-up did not wait on the summaries');
 assert.equal(events.filter(e=>e.type==='answer').at(-1)?.text,'Funding looks ordinary on most markets.');
 const followUp=readFileSync(requests,'utf8').split('\n').filter(Boolean).slice(before).join('\n');
 assert.match(followUp,/not summarized yet: zoom it/,'the unbuilt line reaches the model as a placeholder');
 const db=new DatabaseSync(join(dir,'research-chats',`${thread}.sqlite`),{readOnly:true});
 const cut=db.prepare("select l,i from nodes where text like '%compressor kept failing%'").all();db.close();
 assert.deepEqual(cut,[],'a slow summarizer cuts no line');
}finally{if(child.exitCode===null){child.kill('SIGTERM');await once(child,'exit')}rmSync(dir,{recursive:true,force:true})}
