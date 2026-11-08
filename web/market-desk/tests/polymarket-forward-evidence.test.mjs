import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createResearchJobs} from '../research-jobs.mjs';
import {researchTools} from '../research-mcp.mjs';
import {handleMcpMessage} from '../agent-mcp.mjs';

test('forward evidence exposes the same eligible changes and exclusions as the review',async()=>{
 const dir=mkdtempSync(join(tmpdir(),'poly-evidence-')),clock=Date.now;let jobs;
 try {
  Date.now=()=>1000000;jobs=createResearchJobs({dbPath:join(dir,'db'),storePath:join(dir,'unused')});
  const watch=jobs.createPolymarketWatch({token_id:'123',name:'Example',threshold:.5,op:'>='});
  for(const [observed_at,best_bid,best_ask] of [[1001,.4,.6],[1301,.5,.7],[1601,.6,.8],[1901,.6,null],[2201,.2,.4],[2501,.3,.5]])jobs.recordPolymarketBook(watch.id,{kind:'polymarket_book',token_id:'123',observed_at,best_bid,best_ask});
  Date.now=()=>2601000;
  const tools=researchTools(jobs),review=tools.find(t=>t.name==='review_polymarket_watch').handler({id:watch.id,horizon_seconds:600,evaluated_at:2601});
  assert.match(review.source_sha256,/^[a-f0-9]{64}$/);
  const tool=tools.find(t=>t.name==='list_polymarket_watch_outcomes');assert.ok(tool,'MCP exposes observation-level evidence');
  const page=tool.handler({id:watch.id,horizon_seconds:600,evaluated_at:2601,limit:3,expected_source_sha256:review.source_sha256});
  assert.equal(page.next_offset,3);assert.equal(page.observations[0].status,'eligible');
  assert.equal(page.observations[0].exit_at,1601);assert.ok(Math.abs(page.observations[0].change-.2)<1e-9);
  assert.equal(page.observations[1].status,'excluded_gap_or_missing');
  const next=tool.handler({id:watch.id,horizon_seconds:600,evaluated_at:2601,offset:3,limit:3,expected_source_sha256:review.source_sha256});
  assert.equal(next.next_offset,null);assert.equal(next.observations[0].status,'unavailable');
  assert.equal([...page.observations,...next.observations].filter(x=>x.status==='eligible').length,review.firing.eligible+review.not_firing.eligible);
  const reply=await handleMcpMessage({jsonrpc:'2.0',id:1,method:'tools/call',params:{name:tool.name,arguments:{id:watch.id,horizon_seconds:600,evaluated_at:2601,limit:3}}},{tools,serverInfo:{name:'fixture',version:'1'}});
  assert.equal(reply.result.structuredContent.observations[0].exit_at,1601,'MCP returns the recorded exit');
  assert.throws(()=>tool.handler({id:watch.id,limit:101}),/limit/i);
  assert.throws(()=>tool.handler({id:watch.id,offset:3}),/require evaluated_at and expected_source_sha256/i);
  jobs.recordPolymarketBook(watch.id,{kind:'polymarket_book',token_id:'123',observed_at:1151,best_bid:.4,best_ask:.5});
  assert.throws(()=>tool.handler({id:watch.id,horizon_seconds:600,evaluated_at:2601,offset:3,expected_source_sha256:review.source_sha256}),/changed/i,'late samples cannot silently change pages');
 } finally {Date.now=clock;if(jobs)await jobs.close();rmSync(dir,{recursive:true,force:true});}
});
