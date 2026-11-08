import {test} from 'node:test';
import assert from 'node:assert/strict';
import {studyPolymarketThreshold} from '../research/polymarket-threshold-study.mjs';
import {researchTools} from '../research-mcp.mjs';
import {handleMcpMessage} from '../agent-mcp.mjs';
const history={kind:'polymarket_history',token_id:'123',source:'fixture',observed_at:30000,interval:'1w',fidelity_minutes:60,excluded_invalid:0,truncated:0,rows:[{time:3600,price:.2},{time:7200,price:.4},{time:10800,price:.5},{time:14400,price:.3},{time:25200,price:.4},{time:28800,price:.5}]};
test('threshold study uses a fixed split, excludes crossing and gaps, and keeps missing outcomes unavailable',()=>{
 const result=studyPolymarketThreshold(history,{token_id:'123',split:10800,threshold:.3,op:'>='});
 assert.equal(result.train.eligible,1);assert.equal(result.train.selected,0);assert.equal(result.train.mean_change,null);
 assert.ok(Math.abs(result.train.baseline_mean_change-.2)<1e-12,'baseline includes eligible unselected observations');
 assert.equal(result.holdout.eligible,2);assert.equal(result.holdout.selected,2);assert.ok(Math.abs(result.holdout.mean_change+.05)<1e-12);
 assert.ok(Math.abs(result.holdout.baseline_mean_change+.05)<1e-12,'always-firing rule has the same mean as baseline');
 const empty=studyPolymarketThreshold(history,{token_id:'123',split:1,threshold:.3,op:'>='});assert.equal(empty.train.baseline_mean_change,null,'empty baseline is unavailable');
 assert.equal(result.excluded.crossing_split,1);assert.equal(result.excluded.gap_or_duplicate,1);assert.match(result.note,/not.*(executable|fills)/i);
 assert.throws(()=>studyPolymarketThreshold(history,{token_id:'999',split:10800,threshold:.3,op:'>='}),/token/i);
});
test('MCP uses exact requested token and exposes the study',async()=>{
 let called;const marketData={polymarketHistory:async args=>(called=args,history)};const server={tools:researchTools({}, {}, {marketData}),serverInfo:{name:'test',version:'1'}};
 const response=await handleMcpMessage({jsonrpc:'2.0',id:1,method:'tools/call',params:{name:'study_polymarket_threshold',arguments:{token_id:'123',interval:'1w',split:10800,threshold:.3,op:'>='}}},server);
 assert.equal(response.result.isError,false);assert.equal(called.token_id,'123');assert.equal(response.result.structuredContent.holdout.selected,2);
});

test('chart-driven studies reject provider history that changed after review',async()=>{
 let revision=0,calls=0,saves=0;const marketData={polymarketHistory:async()=>({...history,observed_at:history.observed_at+(++calls),rows:history.rows.map((row,i)=>i===0?{...row,price:row.price+revision}:row)})};
 const server={tools:researchTools({saveComparison:()=>{saves++;return {id:'saved'}}}, {}, {marketData})};
 const call=(name,args)=>handleMcpMessage({jsonrpc:'2.0',id:1,method:'tools/call',params:{name,arguments:args}},server);
 const listed=await call('get_polymarket_price_history',{token_id:'123',interval:'1w'}),fingerprint=listed.result.structuredContent.source_content_sha256;assert.match(fingerprint,/^[a-f0-9]{64}$/);
 const common={token_id:'123',interval:'1w',split:10800,op:'>=',expected_source_content_sha256:fingerprint};
 const sweep=await call('sweep_polymarket_thresholds',{...common,thresholds:[.2,.4]});assert.equal(sweep.result.isError,false);assert.equal(sweep.result.structuredContent.source_content_sha256,fingerprint);
 const saved=await call('save_polymarket_threshold_study',{...common,threshold:.3,question:'Reviewed study'});assert.equal(saved.result.isError,false);assert.equal(saves,1);
 revision=.01;for(const [name,args] of [['save_polymarket_threshold_study',{...common,threshold:.3,question:'Changed study'}],['sweep_polymarket_thresholds',{...common,thresholds:[.2,.4]}],['save_polymarket_threshold_sweep',{...common,thresholds:[.2,.4],question:'Changed sweep'}]]){const reply=await call(name,args);assert.equal(reply.result.isError,true,`${name} must reject revised history`);assert.match(reply.result.content[0].text,/changed/i)}assert.equal(saves,1,'no changed snapshot was saved');
});

test('saved study replays retained history without contacting the provider',async()=>{
 const {mkdtempSync,rmSync}=await import('node:fs');const {tmpdir}=await import('node:os');const {join}=await import('node:path');const {createResearchJobs}=await import('../research-jobs.mjs');
 const dir=mkdtempSync(join(tmpdir(),'poly-study-'));let jobs;
 try{jobs=createResearchJobs({dbPath:join(dir,'research.sqlite'),storePath:join(dir,'unused')});let calls=0;const marketData={polymarketHistory:async()=>{calls++;if(calls>1)throw Error('provider unavailable');return history}};const server={tools:researchTools(jobs,{}, {marketData}),serverInfo:{name:'test',version:'1'}};
 const call=async(name,args)=>{const r=await handleMcpMessage({jsonrpc:'2.0',id:1,method:'tools/call',params:{name,arguments:args}},server);assert.equal(r.result?.isError,false,JSON.stringify(r));return r.result.structuredContent};
 const saved=await call('save_polymarket_threshold_study',{token_id:'123',interval:'1w',split:10800,threshold:.3,op:'>=',question:'Test outcome price'});
 assert.equal(saved.product,'polymarket');assert.equal(saved.snapshot.schema,'polymarket_history');assert.match(saved.snapshot.sha256,/^[a-f0-9]{64}$/);assert.equal(saved.result.holdout.selected,2);
 const list=await call('list_research_comparisons',{});assert.ok(list.comparisons.some(item=>item.id===saved.id),'saved study is discoverable');
 const opened=await call('get_research_comparison',{id:saved.id});assert.equal(opened.result.token_id,'123');assert.equal(opened.snapshot.sha256,saved.snapshot.sha256,'opening reads the saved evidence');
 const replay=await call('replay_polymarket_threshold_study',{id:saved.id});assert.equal(replay.results_match,true);assert.equal(replay.engine_match,true);assert.equal(calls,1,'replay must not fetch the provider');
 }finally{if(jobs)await jobs.close();rmSync(dir,{recursive:true,force:true})}
});
