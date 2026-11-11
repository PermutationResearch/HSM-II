// The turn latency budget through the real workspace server (latency plan item 4, 2026-11-09). The budget here is 1 ms,
// so it is spent before the first step. That step has gathered nothing and still runs its lookup; the step after it
// holds a result, so it is asked to answer with no tools, the person is told, and its record carries the budget.
// The fake provider always asks for one more lookup while it is offered tools.
// Chat-memory summaries share the provider (2026-11-11); the fake leaves them out of its record of research steps.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdtempSync,rmSync,writeFileSync,chmodSync,readFileSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {createTurnTraces} from '../../research/learning/turn-traces.mjs';
import {BUDGET_NOTE} from '../../research/latency/turn-budget.mjs';

const dir=mkdtempSync(join(tmpdir(),'research-budget-')),bin=join(dir,'codex'),seen=join(dir,'seen.jsonl');
writeFileSync(bin,`#!/usr/bin/env node
const readline=require('readline'),fs=require('fs');
readline.createInterface({input:process.stdin}).on('line',line=>{const m=JSON.parse(line),send=v=>console.log(JSON.stringify(v));if(m.id===1)send({id:1,result:{}});else if(m.id===2)send({id:2,result:{thread:{id:'fixture'},model:'fixture-model'}});else if(m.id===3){
 const text=m.params.input[0].text,asked=JSON.parse(text.slice(text.indexOf('\\n\\n')+2)),last=asked.messages[asked.messages.length-1];
 if(!/^You write the memory of|for a memory compressor/.test(String(asked.messages[0]?.content)))fs.appendFileSync(${JSON.stringify(seen)},JSON.stringify({tools:asked.tools.length,last_role:last.role,last:String(last.content).slice(0,400)})+'\\n');
 const reply=asked.tools.length?{content:'',tool_calls:[{name:'research_tool_latency',arguments_json:'{}'}]}:{content:'Tool latency is within its usual range.',tool_calls:[]};
 send({method:'item/agentMessage/delta',params:{delta:JSON.stringify(reply)}});send({method:'turn/completed',params:{turn:{status:'completed'}}})}});
`);chmodSync(bin,0o700);
const child=spawn(process.execPath,[process.env.RESEARCH_SERVER_SCRIPT||'research/local-workspace-server.mjs'],{cwd:new URL('..',import.meta.url),env:{...process.env,MARKET_DESK_HOME:dir,MARKET_DESK_RESEARCH_STORE:join(dir,'fixture.sqlite'),RESEARCH_CODEX_BIN:bin,RESEARCH_FLOW_SCREENER:'0',IRONFLOW_HIP4_RESEARCH_DATASET:'',RESEARCH_TURN_BUDGET_MS:process.env.TEST_TURN_BUDGET_MS??'1'},stdio:['ignore','pipe','pipe']});
let traces;
try{
 let url,output='';for await(const chunk of child.stdout){output+=chunk;url=output.match(/http:\/\/127\.0\.0\.1:\d+\/[a-f0-9]+\//)?.[0];if(url)break}assert.ok(url);
 const origin=new URL(url).origin;
 // Five words, so the gate answers by rule and makes no model call of its own.
 const response=await fetch(url+'ask',{method:'POST',headers:{origin,'content-type':'application/json'},body:JSON.stringify({thread_id:'6c1d7f1f-2e2d-4d69-8a10-1c7e8f4b3d22',provider:'codex',question:'How is tool latency today?'})}),body=await response.text();
 assert.equal(response.status,200,body.slice(0,200));
 const events=body.trim().split('\n').map(JSON.parse),id=events.find(e=>e.type==='trace')?.id;
 assert.ok(events.some(e=>e.type==='done'),`fixture: the turn ran to its end: ${body.slice(-300)}`);
 const steps=events.filter(e=>e.type==='step').map(e=>e.text),notice=steps.filter(t=>/^Answering from the \d+ results? already read/.test(t));
 assert.equal(notice.length,1,`the person is told once that the budget was reached: ${JSON.stringify(steps)}`);
 assert.match(notice[0],/^Answering from the 1 result already read \(\d+ s limit for new lookups reached; charts of them can still be drawn\)$/);
 assert.equal(events.filter(e=>e.type==='answer').at(-1)?.text,'Tool latency is within its usual range.');
 assert.equal(events.filter(e=>e.type==='tool_progress'&&e.status==='completed').length,1,'one lookup ran; a second was never started');
 // What the provider was asked, in order, for the research steps (the reflection after the turn offers no tools either).
 const asked=readFileSync(seen,'utf8').trim().split('\n').map(JSON.parse);
 assert.ok(asked[0].tools>0,'the first step, with nothing gathered yet, is still offered tools');
 assert.equal(asked[1].tools,0,'the step after the lookup is offered none');
 assert.equal(asked[1].last_role,'system');assert.equal(asked[1].last,BUDGET_NOTE,'and is told why');
 traces=createTurnTraces({home:dir});
 const calls=traces.get(id)?.calls?.filter(c=>c.kind==='step');
 assert.deepEqual(calls?.map(c=>c.budget_ms??null),[null,1],`only the forced step's record carries the budget: ${JSON.stringify(calls)}`);
 assert.ok(calls[1].budget_spent_ms>=1);
 console.log(`turn budget: ${notice[0]}`);
}finally{traces?.close?.();child.kill('SIGTERM');if(child.exitCode===null)await once(child,'exit');rmSync(dir,{recursive:true,force:true})}
