import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createResearchJobs} from '../research-jobs.mjs';
import {researchTools} from '../research-mcp.mjs';

test('forward review compares recorded midpoint changes and excludes missing horizons',async()=>{
 const dir=mkdtempSync(join(tmpdir(),'poly-review-')),clock=Date.now;let jobs;
 try{Date.now=()=>1000000;jobs=createResearchJobs({dbPath:join(dir,'db'),storePath:join(dir,'unused')});const watch=jobs.createPolymarketWatch({token_id:'123',name:'Example',threshold:.5,op:'>='});
  const add=(at,bid,ask)=>jobs.recordPolymarketBook(watch.id,{kind:'polymarket_book',token_id:'123',observed_at:at,best_bid:bid,best_ask:ask});
  add(1001,.4,.6);add(1301,.5,.7);add(1601,.6,.8);add(1901,.6,null);add(2201,.2,.4);add(2501,.3,.5);
  Date.now=()=>2601000;const tool=researchTools(jobs).find(t=>t.name==='review_polymarket_watch');assert.ok(tool,'forward review is exposed by MCP');
  const result=await tool.handler({id:watch.id,horizon_seconds:600,evaluated_at:2601});
  assert.equal(result.watch.id,watch.id);assert.equal(result.firing.eligible,1);assert.ok(Math.abs(result.firing.mean_change-.2)<1e-9);assert.equal(result.firing.excluded_gap_or_missing,2);assert.equal(result.not_firing.pending,2);assert.equal(result.firing.mean_change_unit,'outcome token price');assert.match(result.note,/not.*fills/i);
  assert.throws(()=>tool.handler({id:watch.id,horizon_seconds:0}),/horizon/i);assert.throws(()=>tool.handler({id:'unknown'}),/watch not found/i);
 }finally{Date.now=clock;if(jobs)await jobs.close();rmSync(dir,{recursive:true,force:true})}
});
