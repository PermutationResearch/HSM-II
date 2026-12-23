// A claim repair still running at its deadline is stopped, not left running after the turn (2026-11-09 review). The
// fixture CLI answers a tool step and a draft with an unverifiable figure, then never answers the repair. The turn
// waits out the repair deadline (12 s), so this test takes that long.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdtempSync,rmSync,writeFileSync,chmodSync,existsSync,readFileSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';

const dir=mkdtempSync(join(tmpdir(),'research-repair-')),bin=join(dir,'codex'),marker=join(dir,'repair-started'),stopped=join(dir,'repair-stopped');
writeFileSync(bin,`#!/usr/bin/env node
const fs=require('fs'),readline=require('readline');let repair=false;process.on('SIGTERM',()=>{if(repair)fs.writeFileSync(process.env.RESEARCH_STOPPED,'yes');process.exit(0)});
readline.createInterface({input:process.stdin}).on('line',line=>{const m=JSON.parse(line),send=v=>console.log(JSON.stringify(v));if(m.id===1)send({id:1,result:{}});else if(m.id===2)send({id:2,result:{thread:{id:'fixture'}}});else if(m.id===3){const prompt=m.params.input[0].text;
 if(prompt.includes('Rewrite one sentence of a research answer')){repair=true;fs.writeFileSync(process.env.RESEARCH_STARTED,String(process.pid));return}
 const answer=prompt.includes('"role":"tool"')?{content:'Liquidity was roughly 77 thousand dollars per side.',tool_calls:[]}:{content:'',tool_calls:[{name:'workspace_monitor_status',arguments_json:'{}'}]};
 send({method:'item/agentMessage/delta',params:{delta:JSON.stringify(answer)}});send({method:'turn/completed',params:{turn:{status:'completed'}}})}});
`);chmodSync(bin,0o700);
const child=spawn(process.execPath,[process.env.RESEARCH_SERVER_SCRIPT||'research/local-workspace-server.mjs'],{cwd:new URL('..',import.meta.url),env:{...process.env,MARKET_DESK_HOME:dir,MARKET_DESK_RESEARCH_STORE:join(dir,'fixture.sqlite'),RESEARCH_CODEX_BIN:bin,RESEARCH_STARTED:marker,RESEARCH_STOPPED:stopped,RESEARCH_FLOW_SCREENER:'0',IRONFLOW_HIP4_RESEARCH_DATASET:''},stdio:['ignore','pipe','pipe']});
async function waitFor(check,what){for(let i=0;i<60;i++){if(await check())return;await new Promise(resolve=>setTimeout(resolve,50))}throw Error(what)}
try{
 let url,output='';for await(const chunk of child.stdout){output+=chunk;url=output.match(/http:\/\/127\.0\.0\.1:\d+\/[a-f0-9]+\//)?.[0];if(url)break}assert.ok(url);
 const origin=new URL(url).origin,response=await fetch(url+'ask',{method:'POST',headers:{origin,'content-type':'application/json'},body:JSON.stringify({thread_id:'e407a306-cb3d-4726-bc7c-6572bb8b37ca',question:'paper signals'})});assert.equal(response.status,200);
 const events=(await response.text()).trim().split('\n').map(JSON.parse);
 assert.ok(existsSync(marker),`fixture: the turn reached a claim repair: ${JSON.stringify(events.filter(e=>['answer','error','gate'].includes(e.type))).slice(0,400)}`);
 assert.equal(events.find(e=>e.type==='phase'&&e.name==='check')?.claims.unverified,1,'fixture: the repair ran out of time and the sentence shipped marked');
 assert.ok(events.some(e=>e.type==='done'),'fixture: the turn ended');
 await waitFor(()=>existsSync(stopped),'the repair call still running at the deadline was not stopped');
}finally{if(existsSync(marker)){try{process.kill(Number(readFileSync(marker,'utf8')),'SIGTERM')}catch{}}child.kill('SIGTERM');if(child.exitCode===null)await once(child,'exit');rmSync(dir,{recursive:true,force:true})}
