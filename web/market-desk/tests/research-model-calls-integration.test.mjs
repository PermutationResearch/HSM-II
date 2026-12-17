// A turn through the real workspace server leaves one record per model call in its trace (latency plan item 4,
// 2026-11-09): the gate's calls and the research step's, each with the model, its timing and the cached against
// uncached input the provider reported. The gate makes no model call (rules only since 2026-11-11), so none is recorded.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdtempSync,rmSync,writeFileSync,chmodSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {createTurnTraces} from '../../research/learning/turn-traces.mjs';

const dir=mkdtempSync(join(tmpdir(),'research-calls-')),bin=join(dir,'codex');
writeFileSync(bin,`#!/usr/bin/env node
const readline=require('readline');
readline.createInterface({input:process.stdin}).on('line',line=>{const m=JSON.parse(line),send=v=>console.log(JSON.stringify(v));if(m.id===1)send({id:1,result:{}});else if(m.id===2)send({id:2,result:{thread:{id:'fixture'},model:'fixture-model'}});else if(m.id===3){send({method:'thread/tokenUsage/updated',params:{tokenUsage:{last:{inputTokens:120,cachedInputTokens:90,outputTokens:5},modelContextWindow:1000}}});send({method:'item/agentMessage/delta',params:{delta:JSON.stringify({content:'Nothing to report.',tool_calls:[]})}});send({method:'turn/completed',params:{turn:{status:'completed'}}})}});
`);chmodSync(bin,0o700);
const child=spawn(process.execPath,[process.env.RESEARCH_SERVER_SCRIPT||'research/local-workspace-server.mjs'],{cwd:new URL('..',import.meta.url),env:{...process.env,MARKET_DESK_HOME:dir,MARKET_DESK_RESEARCH_STORE:join(dir,'fixture.sqlite'),RESEARCH_CODEX_BIN:bin,RESEARCH_FLOW_SCREENER:'0',IRONFLOW_HIP4_RESEARCH_DATASET:''},stdio:['ignore','pipe','pipe']});
let traces;
try{
 let url,output='';for await(const chunk of child.stdout){output+=chunk;url=output.match(/http:\/\/127\.0\.0\.1:\d+\/[a-f0-9]+\//)?.[0];if(url)break}assert.ok(url);
 const origin=new URL(url).origin;
 const response=await fetch(url+'ask',{method:'POST',headers:{origin,'content-type':'application/json'},body:JSON.stringify({thread_id:'5b0c6e0e-1d1c-4c58-9f0f-0b6d7f3a2c11',provider:'codex',question:'BTC funding?'})}),body=await response.text();
 assert.equal(response.status,200,body.slice(0,200));
 const events=body.trim().split('\n').map(JSON.parse),id=events.find(e=>e.type==='trace')?.id;
 assert.ok(events.some(e=>e.type==='done'),'fixture: the turn ran to its end');assert.ok(id,'fixture: the turn names its trace');
 assert.ok(!events.some(e=>e.type==='model_call'),'the records stay in the trace; the client stream is unchanged');
 traces=createTurnTraces({home:dir});
 const saved=traces.get(id),calls=saved?.calls;
 assert.equal(saved.lifecycle.state,'finished','the trace has one committed terminal state');
 assert.ok(saved.lifecycle.history.indexOf('claim_checked')<saved.lifecycle.history.indexOf('answer_ready'));
 assert.match(saved.code.host.tree_sha256,/^[a-f0-9]{64}$/,'the host context builder and adapters are fingerprinted');
 assert.ok(saved.code.host.files>100,'the real host module set is covered');
 assert.equal(saved.code.settings.node_version,process.versions.node);
 assert.ok(Number.isFinite(saved.code.settings.turn_budget_ms));
 assert.ok(Array.isArray(calls)&&calls.length,`the trace holds the turn's model calls: ${JSON.stringify(traces.get(id))?.slice(0,300)}`);
 const kinds=calls.map(c=>c.kind);
 assert.ok(!kinds.includes('gate'),`the gate makes no model call: ${kinds}`);
 assert.ok(calls.some(c=>c.kind==='step'&&c.step===0),`the research step's call is recorded with its step: ${JSON.stringify(calls.map(c=>[c.kind,c.step]))}`);
 for(const c of calls){
  assert.equal(c.provider,'codex');assert.equal(c.model,'fixture-model',`${c.kind}: the model that answered`);
  assert.equal(c.input_tokens,120);assert.equal(c.cached_input_tokens,90);assert.equal(c.uncached_input_tokens,30,`${c.kind}: uncached is input less cached`);
  assert.equal(c.output_tokens,5);assert.equal(c.ok,true);
  assert.ok(Number.isFinite(c.ms)&&c.ms>=0&&Number.isFinite(c.ttft_ms)&&c.ttft_ms<=c.ms&&c.decode_ms===c.ms-c.ttft_ms,`${c.kind}: total, first-output and decode times: ${JSON.stringify(c)}`);
 }
 console.log(`model calls recorded: ${kinds.join(', ')}`);
}finally{traces?.close?.();child.kill('SIGTERM');if(child.exitCode===null)await once(child,'exit');rmSync(dir,{recursive:true,force:true})}
