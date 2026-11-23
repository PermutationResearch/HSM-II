import test from 'node:test';
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {spawn} from 'node:child_process';
import {mkdtempSync,writeFileSync,chmodSync,rmSync,readFileSync,existsSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';

test('Research Chat compares two Codex routes with Sentinel and saves the result',async t=>{
 const home=mkdtempSync(join(tmpdir(),'research-codex-comparison-'));const bin=join(home,'codex'),models=join(home,'models.log');
 writeFileSync(bin,`#!/usr/bin/env node\nconst fs=require('fs');let b='';process.stdin.on('data',c=>{b+=c;let i;while((i=b.indexOf('\\n'))>=0){let m=JSON.parse(b.slice(0,i));b=b.slice(i+1);if(m.id===1)console.log(JSON.stringify({id:1,result:{}}));if(m.id===2){fs.appendFileSync(process.env.MODEL_LOG,(m.params.model||'default')+'\\n');console.log(JSON.stringify({id:2,result:{thread:{id:'t'},model:m.params.model||'default'}}));}if(m.id===3){console.log(JSON.stringify({method:'item/completed',params:{item:{type:'agentMessage',id:'f',phase:'final_answer',text:'{"content":"Local access is convenient.","tool_calls":[]}'}}}));console.log(JSON.stringify({method:'turn/completed',params:{turn:{status:'completed'}}}));}}});\n`);chmodSync(bin,0o755);
 let sentinelCalls=0;const sentinel=createServer(async(req,res)=>{sentinelCalls++;let body='';for await(const c of req)body+=c;res.setHeader('content-type','application/json');if(req.url==='/inspect')return res.end(JSON.stringify({suspicious:false,reason:'allowed',_meta:{degraded:false,enforcement:{mode:'observe',shadowMode:true}}}));if(req.url.startsWith('/api/sentinel/reputation'))return res.end(JSON.stringify({combinedScore:0,confidence:0.05,evidenceStatus:'cold_start',modelVersion:'fixture',reasonCodes:[]}));res.writeHead(404).end();});
 await new Promise(resolve=>sentinel.listen(0,'127.0.0.1',resolve));
 const env={...process.env,NODE_TEST_CONTEXT:'1',MARKET_DESK_HOME:home,MARKET_DESK_STORE:join(home,'harness.sqlite'),RESEARCH_WORKSPACE_PORT:'0',RESEARCH_CODEX_BIN:bin,MODEL_LOG:models,RESEARCH_SENTINEL_URL:`http://127.0.0.1:${sentinel.address().port}`,RESEARCH_SENTINEL_API_KEY:'fixture'};
 const child=spawn(process.execPath,[fileURLToPath(new URL('../research/local-workspace-server.mjs',import.meta.url))],{env,stdio:['ignore','pipe','pipe']});
 t.after(async()=>{child.kill('SIGTERM');if(child.exitCode===null)await new Promise(resolve=>child.once('exit',resolve));sentinel.closeAllConnections();await new Promise(resolve=>sentinel.close(resolve));rmSync(home,{recursive:true,force:true});});
 const url=await new Promise((resolve,reject)=>{let out='',err='';const timer=setTimeout(()=>reject(Error(`Server did not start: ${err}`)),30000);child.stderr.on('data',c=>err+=c);child.stdout.on('data',c=>{out+=c;const m=out.match(/Research workspace: (http:\/\/\S+)/);if(m){clearTimeout(timer);resolve(m[1]);}});child.once('exit',code=>{clearTimeout(timer);reject(Error(`Server exited ${code}: ${err}`));});});
 const thread_id='c407a306-cb3d-4726-bc7c-6572bb8b37cf';const request={question:'Explain the outlook',provider:'codex',compare_provider:'codex-luna',thread_id,attachment:{name:'brief.pdf',text:'Synthetic source text'},inspect_context:true,reputation_subject:'tool:synthetic:test:v1'};
 const send=body=>fetch(new URL('ask',url),{method:'POST',headers:{'content-type':'application/json',origin:new URL(url).origin},body:JSON.stringify(body)});
 // Since the durable sessions of 2026-11-16 a refused turn answers 200 and reports the refusal inside its stream.
 const refused=async response=>{assert.equal(response.status,200);const events=(await response.text()).trim().split('\n').map(JSON.parse);assert.ok(events.some(e=>e.type==='error'));assert.equal(events.at(-1).status,'failed')};
 const denied=await send({...request,require_verified:true});await refused(denied);assert.equal(sentinelCalls,0,'verification must be required before Sentinel sees the context');assert.equal(existsSync(models),false,'ordinary model routes must not receive the prompt');
 const malformed=await send({...request,require_verified:'true'});await refused(malformed);
 const noComparison=await send({...request,compare_provider:undefined,require_verified:true});await refused(noComparison);assert.equal(sentinelCalls,0);assert.equal(existsSync(models),false);
 const response=await send(request);
 assert.equal(response.status,200,await response.clone().text());const events=(await response.text()).trim().split('\n').map(JSON.parse);const result=events.find(e=>e.name==='compare_models')?.data;assert.ok(result);assert.deepEqual(result.results.map(x=>x.status),['answered','answered']);assert.equal(result.synthesis.status,'answered');assert.equal(result.inspection.status,'inspected');assert.equal(result.inspection.degraded,false);assert.equal(result.reputation.status,'available');assert.ok(readFileSync(models,'utf8').split('\n').includes('gpt-6-luna'));
 const threads=await(await fetch(new URL('threads',url))).json();assert.ok(threads.threads.find(x=>x.id===thread_id).turns.at(-1).events.some(e=>e.name==='compare_models'));
});
