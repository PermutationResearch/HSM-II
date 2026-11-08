import {test} from 'node:test';
import assert from 'node:assert/strict';
import {researchMarketPulse} from '../../research/core/market-pulse.mjs';
import {researchTools} from '../research-mcp.mjs';
import {handleMcpMessage} from '../agent-mcp.mjs';
import {runAgentTurn} from '../../research/core/local-research-agent.mjs';
import {createResearchJobs} from '../research-jobs.mjs';
import {monitorPolymarketBooks} from '../research/polymarket-forward-monitor.mjs';
import {mkdtemp,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';

test('pulse separates current observed states from stale or unverified rules',()=>{
 const now=2000,base={id:'a',name:'Rule',status:'observed',calculation_version:'matched',latest:{entity:'NVDA',at:1950,firing:true},observation_freshness:{status:'fresh'},forward:{mean:99}};
 const monitors=[{product:'trenches',status:'ok',checked_at:1990,report:{signals:[base,{...base,id:'stale',observation_freshness:{status:'stale'}},{...base,id:'legacy',calculation_version:'unverified_legacy'},{...base,id:'rejected',input_sampling:{last_sample:{eligible:false}}}]}},{product:'polymarket_watch_rules',status:'ok',checked_at:1995,report:{signals:[{id:'p',name:'Watch',status:'ok',token_id:'123',latest:{at:1980,firing:false},observation_freshness:{status:'fresh'}}]}},{product:'pinechart',status:'ok',checked_at:1000,report:{signals:[{...base,id:'old'}]}}];
 const result=researchMarketPulse(monitors,now);assert.deepEqual(result.counts,{firing:1,not_firing:1,unknown:4});assert.equal(result.signals.find(x=>x.id==='a').entity,'NVDA');assert.equal(result.signals.find(x=>x.id==='p').entity,'123');assert.match(result.signals.find(x=>x.id==='rejected').reason,/input/i);assert.match(result.signals.find(x=>x.id==='old').reason,/monitor/i);assert.equal('forward' in result.signals[0],false,'the pulse does not combine non-comparable performance');
});
test('pulse displays saved research conditions without inventing missing rules',()=>{
 const now=2000,base={id:'a',name:'Rule',status:'observed',calculation_version:'matched',latest:{entity:'NVDA',at:1950,firing:true},observation_freshness:{status:'fresh'}};
 const monitors=[{product:'trenches',status:'ok',checked_at:1990,report:{signals:[{...base,rule:[{id:'spread',op:'<=',value:1},{id:'flow',op:'>',right_id:'baseline'}]},{...base,id:'missing'},{...base,id:'invalid',rule:[{id:'spread',op:'?',value:2}]}]}},{product:'polymarket_watch_rules',status:'ok',checked_at:1990,report:{signals:[{...base,id:'poly',status:'ok',rule:[{id:'midpoint',op:'>',value:.5}]}]}}];
 const result=researchMarketPulse(monitors,now);
 assert.equal(result.signals.find(row=>row.id==='a').condition,'spread <= 1 AND flow > baseline');
 assert.equal(result.signals.find(row=>row.id==='poly').condition,'midpoint > 0.5');
 assert.equal(result.signals.find(row=>row.id==='missing').condition,null);
 assert.equal(result.signals.find(row=>row.id==='invalid').condition,null);
});
test('pulse bounds its display and labels truncated counts',()=>{
 const s={id:'x',name:'Rule',status:'observed',calculation_version:'matched',latest:{entity:'X',at:995,firing:true},observation_freshness:{status:'fresh'}};
 const result=researchMarketPulse([{product:'trenches',status:'ok',checked_at:1000,report:{signals:Array.from({length:101},(_,i)=>({...s,id:String(i)}))}}],1000);
 assert.equal(result.signals.length,100);assert.equal(result.total_signals,101);assert.equal(result.truncated,true);assert.equal(result.counts.firing,100);
});
test('pulse pages and filters without mixing changing monitor snapshots',async()=>{
 const now=Math.floor(Date.now()/1000),signal={id:'x',name:'Rule',status:'observed',calculation_version:'matched',latest:{entity:'X',at:now-1,firing:true},observation_freshness:{status:'fresh'}};
 const monitors=[{product:'trenches',status:'ok',checked_at:now,report:{signals:Array.from({length:101},(_,i)=>({...signal,id:String(i)}))}},{product:'pinechart',status:'ok',checked_at:now,report:{signals:[{...signal,id:'pine'}]}}];
 const jobs={monitorStatus:()=>monitors},tools=researchTools(jobs,{}),call=async args=>(await handleMcpMessage({jsonrpc:'2.0',id:1,method:'tools/call',params:{name:'research_market_pulse',arguments:args}},{tools})).result;
 const first=(await call({})).structuredContent;assert.equal(first.next_offset,100);assert.equal(first.total_signals,102);assert.match(first.source_sha256,/^[a-f0-9]{64}$/);
 const second=(await call({offset:100,as_of:first.as_of,expected_source_sha256:first.source_sha256})).structuredContent;assert.deepEqual(second.signals.map(row=>row.id),['100','pine']);assert.equal(second.next_offset,null);
 const filtered=(await call({product:'pinechart'})).structuredContent;assert.equal(filtered.total_signals,1);assert.equal(filtered.signals[0].id,'pine');
 assert.equal((await call({product:'pinechart',offset:1,as_of:first.as_of,expected_source_sha256:first.source_sha256})).isError,true,'a snapshot is bound to the selected product');
 assert.equal((await call({offset:100})).isError,true,'later pages require a snapshot and time');
 monitors[0].report.signals.push({...signal,id:'new'});assert.equal((await call({offset:100,as_of:first.as_of,expected_source_sha256:first.source_sha256})).isError,true,'changed source must be rejected');
});
test('pagination ignores derived wall-clock freshness and evaluates at the pinned time',()=>{
 const watch={id:'w',name:'Watch',active:true,token_id:'123',threshold:.5,op:'>',latest:{observed_at:999,firing:true},freshness:{status:'fresh',age_seconds:1}};
 const monitor={product:'polymarket',status:'ok',checked_at:1000,stale:false,report:{errors:[]}};
 const first=researchMarketPulse([monitor],1000,[watch],{limit:1});
 const later=researchMarketPulse([{...monitor,stale:true}],1000,[{...watch,freshness:{status:'stale',age_seconds:2000}}],{expected_source_sha256:first.source_sha256});
 assert.equal(later.source_sha256,first.source_sha256);assert.equal(later.signals[0].state,'firing');
});
test('MCP and agent expose the same bounded monitored evidence',async()=>{
 const now=Math.floor(Date.now()/1000),signal={id:'x',name:'Rule',status:'observed',calculation_version:'matched',latest:{entity:'NVDA',at:now-1,firing:true},observation_freshness:{status:'fresh'}};
 const jobs={monitorStatus:()=>[{product:'trenches',status:'ok',checked_at:now,report:{signals:[signal]}}]},tools=researchTools(jobs,{});
 const reply=await handleMcpMessage({jsonrpc:'2.0',id:1,method:'tools/call',params:{name:'research_market_pulse',arguments:{}}},{tools});assert.equal(reply.result.structuredContent.counts.firing,1);
 const events=[];let step=0;await runAgentTurn({question:'Show the signal pulse',tools,emit:e=>events.push(e),modelCall:async({messages})=>{if(step++===0)return {tool_calls:[{function:{name:'research_market_pulse',arguments:{}}}]};if(step===2){const hints=JSON.parse(messages.at(-1).content).presentation_hints;return {tool_calls:[{function:{name:'present_evidence_visual',arguments:{evidence_id:hints.evidence_id,visual_index:0}}}]}}return {content:'The recorded signal state is shown.'}}});
 const spec=events.filter(e=>e.type==='ui_spec'&&!e.partial).at(-1)?.spec;assert.equal(spec.elements.root.props.grid.records[0].entity,'NVDA');assert.equal(spec.elements.root.props.grid.records[0].state,'firing');
});
test('large pulse keeps its visual handle available to the agent',async()=>{
 const now=Math.floor(Date.now()/1000),signals=Array.from({length:100},(_,i)=>({id:String(i),name:`Rule ${i}`,status:'error',calculation_version:'unverified_legacy',latest:{at:now-2000,firing:null},observation_freshness:{status:'stale'},input_sampling:{last_sample:{eligible:false}}}));
 const tools=researchTools({monitorStatus:()=>[{product:'trenches',status:'partial',checked_at:now,report:{signals}}]},{}),events=[];let step=0;
 await runAgentTurn({question:'Show all monitored signals',tools,emit:event=>events.push(event),modelCall:async({messages})=>{if(step++===0)return {tool_calls:[{function:{name:'research_market_pulse',arguments:{}}}]};if(step===2){const envelope=JSON.parse(messages.at(-1).content);assert.ok(envelope.model_context_truncated);assert.equal(envelope.signals.length,10);return {tool_calls:[{function:{name:'present_evidence_visual',arguments:{evidence_id:envelope.presentation_hints.evidence_id,visual_index:0}}}]}}return {content:'The bounded pulse is shown.'}}});
 const spec=events.filter(event=>event.type==='ui_spec'&&!event.partial).at(-1)?.spec;assert.equal(spec.elements.root.props.grid.records.length,100);
});
test('missing or ambiguous evidence stays unknown',()=>{
 const signal={id:'x',name:'X',status:'observed',calculation_version:'matched',latest:{at:995,firing:true},observation_freshness:{status:'fresh'}};
 const result=researchMarketPulse([{product:'thelma',status:'ok',checked_at:1000,report:{signals:[signal,{...signal,id:'future',latest:{entity:'X',at:1001,firing:true}},{...signal,id:'unknown',latest:{entity:'X',at:995,firing:null}}]}}],1000);
 assert.equal(result.counts.unknown,3);assert.equal(result.signals.every(x=>x.state==='unknown'),true);assert.equal(researchMarketPulse([],1000).signals.length,0);
});
test('pulse includes active Polymarket midpoint watches and preserves failed polls',async()=>{
 const now=Math.floor(Date.now()/1000),watch={id:'watch',name:'Above half',active:true,token_id:'123',threshold:.5,op:'>',freshness:{status:'fresh'},latest:{observed_at:now-1,firing:true}};
 const monitors=[{product:'polymarket',status:'partial',checked_at:now,report:{errors:[{id:'failed',error:'offline'}]}}];
 const watches=[watch,{...watch,id:'failed'},{...watch,id:'stale',latest:{observed_at:now-901,firing:true}},{...watch,id:'retired',active:false}];
 const result=researchMarketPulse(monitors,now,watches);
 assert.equal(result.signals.length,3);assert.equal(result.signals.find(x=>x.id==='watch').state,'firing');assert.equal(result.signals.find(x=>x.id==='watch').entity,'123');assert.equal(result.signals.find(x=>x.id==='failed').state,'unknown');assert.match(result.signals.find(x=>x.id==='failed').reason,/offline/);assert.equal(result.signals.find(x=>x.id==='stale').state,'unknown');
 assert.equal(researchMarketPulse([],now,[watch]).signals[0].state,'unknown','a recent sample alone does not establish a healthy monitor');
 const incomplete=researchMarketPulse(monitors,now,[{...watch,threshold:null}]).signals[0];assert.equal(incomplete.state,'unknown');assert.equal(incomplete.condition,null);assert.match(incomplete.reason,/threshold/);
 const tools=researchTools({monitorStatus:()=>monitors,listPolymarketWatches:()=>watches},{});
 const response=await handleMcpMessage({jsonrpc:'2.0',id:1,method:'tools/call',params:{name:'research_market_pulse',arguments:{}}},{tools});assert.equal(response.result.structuredContent.signals.find(x=>x.id==='watch').state,'firing');
});
test('persisted midpoint watches reach the MCP pulse and retire cleanly',async()=>{
 const dir=await mkdtemp(join(tmpdir(),'research-pulse-'));let jobs;const originalNow=Date.now;
 try{
  jobs=createResearchJobs({dbPath:join(dir,'research.sqlite'),storePath:join(dir,'unused.sqlite')});
  const watch=jobs.createPolymarketWatch({token_id:'123',name:'Above half',threshold:.5,op:'>'}),at=watch.frozen_at+1;
  Date.now=()=>at*1000;await monitorPolymarketBooks(jobs,{now:at,marketData:{polymarketBook:async()=>({kind:'polymarket_book',token_id:'123',observed_at:at,best_bid:.6,best_ask:.8})}});
  const tools=researchTools(jobs,{}),response=await handleMcpMessage({jsonrpc:'2.0',id:1,method:'tools/call',params:{name:'research_market_pulse',arguments:{}}},{tools});const signal=response.result.structuredContent.signals.find(s=>s.id===watch.id);assert.equal(signal?.state,'firing');assert.equal(signal.condition,'Midpoint > 0.5');assert.equal(signal.last_midpoint,.7);
  const stored=jobs.listPolymarketWatches(),first=researchMarketPulse(jobs.monitorStatus(),at,stored);assert.throws(()=>researchMarketPulse(jobs.monitorStatus(),at,stored.map(w=>({...w,threshold:.8})),{expected_source_sha256:first.source_sha256}),/snapshot changed/);
  jobs.retirePolymarketWatch(watch.id);assert.equal(researchMarketPulse(jobs.monitorStatus(),at,jobs.listPolymarketWatches()).signals.some(s=>s.id===watch.id),false);
 }finally{Date.now=originalNow;await jobs?.close();await rm(dir,{recursive:true,force:true})}
});

test('a failed workspace review makes earlier product states unknown and changes pagination identity',()=>{
 const at=1700000000,signal={id:'a',name:'Example',status:'observed',calculation_version:'matched',latest:{entity:'BTC',at:at-60,firing:true},observation_freshness:{status:'fresh'}};
 const product={product:'trenches',status:'ok',checked_at:at-30,report:{signals:[signal]}},healthy={product:'workspace',status:'ok',checked_at:at-30},failed={product:'workspace',status:'error',checked_at:at};
 const before=researchMarketPulse([product,healthy],at,[],{product:'trenches'});assert.equal(before.signals[0].state,'firing');
 const after=researchMarketPulse([product,failed],at,[],{product:'trenches'});assert.equal(after.signals[0].state,'unknown');assert.match(after.signals[0].reason,/workspace review failed/i);assert.notEqual(after.source_sha256,before.source_sha256);assert.throws(()=>researchMarketPulse([product,failed],at,[],{product:'trenches',expected_source_sha256:before.source_sha256}),/snapshot changed/);
 assert.equal(researchMarketPulse([{...product,checked_at:at},failed],at,[],{product:'trenches'}).signals[0].state,'unknown','same-second ordering is ambiguous');
 assert.equal(researchMarketPulse([{...product,checked_at:at+1},failed],at+1,[],{product:'trenches'}).signals[0].state,'firing','a later product review can recover');
 assert.equal(researchMarketPulse([product],at,[],{product:'trenches'}).signals[0].state,'firing','legacy monitor stores remain usable');
});
