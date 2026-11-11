// Chat memory through the real workspace server (2026-11-11). The memory compressor used to call `codex exec` on the
// main Codex account; with that account at its usage limit every summary fell back to a 512-byte cut, and a follow-up
// lost the part of the previous answer it asked about. Here `codex exec` fails the same way, so summaries must come
// through the turn's provider router, and the next turn must receive the previous answer in full.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdtempSync,rmSync,writeFileSync,chmodSync,readFileSync,existsSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {DatabaseSync} from 'node:sqlite';

const dir=mkdtempSync(join(tmpdir(),'research-memory-provider-')),bin=join(dir,'codex'),requests=join(dir,'requests.log');
const answer=`${'The board lists many markets with ordinary funding. '.repeat(14)}The most negative market is ZQXMARKET.`;
writeFileSync(bin,`#!/usr/bin/env node
if(process.argv[2]==='exec'){console.error('You have hit your usage limit.');process.exit(1)}
const fs=require('fs'),readline=require('readline');
readline.createInterface({input:process.stdin}).on('line',line=>{const m=JSON.parse(line),send=v=>console.log(JSON.stringify(v));if(m.id===1)send({id:1,result:{}});else if(m.id===2)send({id:2,result:{thread:{id:'fixture'},model:'fixture-model'}});else if(m.id===3){fs.appendFileSync(process.env.TEST_REQUESTS,line+'\\n');send({method:'item/agentMessage/delta',params:{delta:JSON.stringify({content:${JSON.stringify(answer)},tool_calls:[]})}});send({method:'turn/completed',params:{turn:{status:'completed'}}})}});
`);chmodSync(bin,0o700);
const thread='6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a5b';
const child=spawn(process.execPath,[process.env.RESEARCH_SERVER_SCRIPT||'research/local-workspace-server.mjs'],{cwd:new URL('..',import.meta.url),env:{...process.env,MARKET_DESK_HOME:dir,MARKET_DESK_RESEARCH_STORE:join(dir,'fixture.sqlite'),RESEARCH_CODEX_BIN:bin,RESEARCH_LOOP_PROVIDER:'codex',RESEARCH_MEMORY_PROVIDER:'',TEST_REQUESTS:requests,RESEARCH_FLOW_SCREENER:'0',IRONFLOW_HIP4_RESEARCH_DATASET:''},stdio:['ignore','pipe','pipe']});
try{
 let url,output='';for await(const chunk of child.stdout){output+=chunk;url=output.match(/http:\/\/127\.0\.0\.1:\d+\/[a-f0-9]+\//)?.[0];if(url)break}assert.ok(url);
 const origin=new URL(url).origin,ask=async question=>{const r=await fetch(url+'ask',{method:'POST',headers:{origin,'content-type':'application/json'},body:JSON.stringify({thread_id:thread,provider:'codex',question})}),body=await r.text();assert.equal(r.status,200,body.slice(0,200));const events=body.trim().split('\n').map(JSON.parse);assert.ok(events.some(e=>e.type==='done'),`fixture: the turn ran to its end: ${body.slice(-300)}`);return events};
 await ask('is funding crazy anywhere on hyperliquid');
 const before=existsSync(requests)?readFileSync(requests,'utf8').split('\n').filter(Boolean).length:0;
 await ask('why is the most negative one so negative');
 const followUp=readFileSync(requests,'utf8').split('\n').filter(Boolean).slice(before).map(l=>JSON.parse(l)?.params?.input?.map?.(x=>x.text).join('\n')??l).join('\n');
 assert.match(followUp,/ZQXMARKET/,'the follow-up turn sees the end of the previous answer, past any 512-byte summary');
 const db=new DatabaseSync(join(dir,'research-chats',`${thread}.sqlite`),{readOnly:true});
 const nodes=db.prepare('select l,i,text from nodes').all();db.close();
 assert.ok(nodes.length,'fixture: the memory built summaries');
 const cut=nodes.filter(n=>n.text.includes('[cut: the compressor kept failing]'));
 assert.deepEqual(cut.map(n=>`${n.l}.${n.i}`),[],'summaries come from the provider router, not a failing `codex exec`');
}finally{if(child.exitCode===null){child.kill('SIGTERM');await once(child,'exit')}rmSync(dir,{recursive:true,force:true})}
