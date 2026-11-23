import { test } from 'node:test';
import assert from 'node:assert/strict';
import { shadowBookDataset } from '../research/pinechart-shadow-research.mjs';
import { checkData } from '../research/common-engine.mjs';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { researchTools } from '../research-mcp.mjs';
import { handleMcpMessage } from '../agent-mcp.mjs';

test('shadow research uses only adjacent future receipt buckets as outcomes', () => {
  const source={kind:'pinechart_shadow_book',source:'fixture',interval_seconds:300,market:{coin:'#10',expiry:3000},rows:[
    {received_at:600,mid:.5,spread:.02},{received_at:900,mid:.6,spread:.03},{received_at:1500,mid:.7,spread:.04}
  ]};
  const dataset=shadowBookDataset(source);
  assert.equal(dataset.rows.length,3);assert.ok(Math.abs(dataset.rows[0].outcome.value-.1)<1e-12);
  assert.equal(dataset.rows[0].facts.midpoint.available_at,600);assert.equal(dataset.rows[0].outcome.available_at,900);
  assert.equal(dataset.rows[1].outcome.value,null,'a missing bucket does not create an outcome');
  assert.equal(dataset.rows[2].outcome.value,null,'latest observation has no future outcome');
  assert.equal(checkData(dataset,[{id:'midpoint'}],899).coverage.outcome_eligible,0,'future receipt is not known yet');
  assert.equal(checkData(dataset,[{id:'midpoint'}],1501).coverage.outcome_eligible,1);
  assert.match(dataset.costs.description,/not modeled/i);assert.equal(dataset.outcome.unit,'binary_price_change');
});

test('MCP research check uses recorded books and preserves unavailable outcomes', async () => {
  const dir=mkdtempSync(join(tmpdir(),'shadow-research-'));
  try {
    const events=[{type:'start',time:1000,coin:'#10',target:100,expiry:9999999},...[600000,900000,1500000].map((time,i)=>({type:'book',time,coin:'#10',data:{coin:'#10',time,levels:[[{px:String(.4+i*.05)}],[{px:String(.5+i*.05)}]]}}))];
    writeFileSync(join(dir,'shadow-1.jsonl'),events.map(e=>JSON.stringify(e)).join('\n')+'\n');
    const server={tools:researchTools({}, {pineShadow:dir}),serverInfo:{name:'test',version:'1'}};
    const response=await handleMcpMessage({jsonrpc:'2.0',id:1,method:'tools/call',params:{name:'research_pinechart_shadow',arguments:{action:'check',request_json:JSON.stringify({features:[{id:'midpoint'}],evaluated_at:1600})}}},server);
    assert.equal(response.result.isError,false);const result=response.result.structuredContent;
    assert.equal(result.source_coverage.sampled_observations,3);assert.equal(result.coverage.outcome_eligible,1);
    assert.equal(result.outcome.unit,'binary_price_change');assert.match(result.assumptions,/not strategy returns/i);
    const tool=server.tools.find(item=>item.name==='research_pinechart_shadow');const request={features:[{id:'midpoint'}],evaluated_at:1600,expected_shadow:{coin:'#99',connection_started_at:1}};await assert.rejects(()=>tool.handler({action:'check',request_json:JSON.stringify(request)}),/connection changed/i);request.expected_shadow.coin='#10';const matched=await tool.handler({action:'check',request_json:JSON.stringify(request)});assert.equal(matched.source_coverage.market.coin,'#10');
  } finally {rmSync(dir,{recursive:true,force:true});}
});
