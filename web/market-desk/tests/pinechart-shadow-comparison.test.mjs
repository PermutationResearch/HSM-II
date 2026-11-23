// These turns check which tools the agent is authorized to use by reading the full tool list, so the tool map
// (which shows only loaded groups) is off here; tests/tool-map.test.mjs checks permission with the map on.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { createResearchJobs } from '../research-jobs.mjs';
import { researchTools } from '../research-mcp.mjs';
import { handleMcpMessage } from '../agent-mcp.mjs';
import { comparisonSpecStream } from '../../research/core/json-runtime/comparison-specstream.mjs';
import { runAgentTurn } from '../../research/core/local-research-agent.mjs';

test('shadow comparison replays its captured receipt-time dataset after source removal', async () => {
  const dir=mkdtempSync(join(tmpdir(),'shadow-comparison-')),path=join(dir,'shadow-1.jsonl');let jobs;
  try {
    const events=[{type:'start',time:1000,coin:'#10',target:100,expiry:99999999},...[600000,900000,1200000,1500000,1800000,2100000].map((time,i)=>({type:'book',time,coin:'#10',data:{coin:'#10',time,levels:[[{px:String(.4+i*.01)}],[{px:String(.5+i*.01)}]]}}))];
    writeFileSync(path,events.map(x=>JSON.stringify(x)).join('\n')+'\n');jobs=createResearchJobs({dbPath:join(dir,'research.sqlite'),storePath:join(dir,'unused')});
    const server={tools:researchTools(jobs,{pineShadow:dir}),serverInfo:{name:'test',version:'1'}};
    const call=async(name,args)=>{const r=await handleMcpMessage({jsonrpc:'2.0',id:1,method:'tools/call',params:{name,arguments:args}},server);assert.equal(r.result?.isError,false,JSON.stringify(r));return r.result.structuredContent;};
    const request={features:[{id:'midpoint'}],split:1500,evaluated_at:2200,alternatives:[{name:'Higher',rule:[{id:'midpoint',op:'>',value:.46}]},{name:'Lower',rule:[{id:'midpoint',op:'<=',value:.46}]}]};
    const saved=await call('run_research_comparison',{product:'pinechart_shadow',question:'Compare midpoint conditions',request_json:JSON.stringify(request)});
    assert.equal(saved.result.check.outcome.unit,'binary_price_change');assert.match(saved.snapshot.sha256,/^[a-f0-9]{64}$/);
    assert.deepEqual(saved.result.check.source_coverage.market,{coin:'#10',target:100,expiry:99999.999},'saved evidence identifies the contract in the recording');
    const spec=[...comparisonSpecStream(saved)].at(-1);
    assert.deepEqual(spec.elements.root.props.check.source_coverage.retention,{sampled_observations:6,retained_observations:6,omitted_observations:0,truncated:false},'the visual retains the recorded sample coverage');
    const bound={...request,expected_shadow:{coin:'#10',connection_started_at:1}};
    const boundSaved=await call('run_research_comparison',{product:'pinechart_shadow',question:'Bound comparison',request_json:JSON.stringify(bound)});
    assert.equal(boundSaved.request.expected_shadow.coin,'#10');
    for(const expected_shadow of [{coin:'#11',connection_started_at:1},{coin:'#10',connection_started_at:2}]){
      const changed=await handleMcpMessage({jsonrpc:'2.0',id:2,method:'tools/call',params:{name:'run_research_comparison',arguments:{product:'pinechart_shadow',question:'Changed source',request_json:JSON.stringify({...request,expected_shadow})}}},server);
      assert.equal(changed.result.isError,true,'a different market or connection must not be silently scored');
    }
    const missingSplit=await handleMcpMessage({jsonrpc:'2.0',id:3,method:'tools/call',params:{name:'run_research_comparison',arguments:{product:'pinechart_shadow',question:'Missing split',request_json:JSON.stringify({...bound,split:1450})}}},server);
    assert.equal(missingSplit.result.isError,true,'the selected split must still be in the captured data');
    const bad=await handleMcpMessage({jsonrpc:'2.0',id:1,method:'tools/call',params:{name:'run_research_comparison',arguments:{product:'pinechart_shadow',question:'Bad source',request_json:JSON.stringify({...request,source:{market_id:99}})}}},server);
    assert.equal(bad.result.isError,true,'unimplemented source selection cannot be silently ignored');
    const historyTool=server.tools.find(tool=>tool.name==='research_pinechart_shadow_history');const history=await historyTool.handler({coin:'#10',action:'check',request_json:JSON.stringify({features:request.features,evaluated_at:2200})});
    const historyRequest={...request,source:{coin:'#10'},expected_history_sha256:history.provenance.sha256};
    const historySaved=await call('run_research_comparison',{product:'pinechart_shadow_history',question:'Compare archived midpoint conditions',request_json:JSON.stringify(historyRequest)});assert.equal(historySaved.result.check.source_coverage.markets[0],'#10');assert.equal(historySaved.result.check.source_coverage.connections,1);assert.match(historySaved.snapshot.sha256,/^[a-f0-9]{64}$/);
    const mismatch=await handleMcpMessage({jsonrpc:'2.0',id:4,method:'tools/call',params:{name:'run_research_comparison',arguments:{product:'pinechart_shadow_history',question:'Changed history',request_json:JSON.stringify({...historyRequest,expected_history_sha256:'0'.repeat(64)})}}},server);assert.equal(mismatch.result.isError,true,'changed inspected history is rejected');
    const relationshipRequest={feature:{id:'midpoint'},split:1500,evaluated_at:2200};
    const relationship=await historyTool.handler({coin:'#10',action:'relationship',request_json:JSON.stringify(relationshipRequest)});
    const relationshipSaved=await call('save_relationship_experiment',{product:'pinechart_shadow_history',question:'Midpoint relationship',request_json:JSON.stringify({...relationshipRequest,source:{coin:'#10'},expected_history_sha256:relationship.provenance.sha256})});
    assert.match(relationshipSaved.result.assumptions,/not.*fills/i);
    const liveRelation=await call('research_pinechart_shadow',{action:'relationship',request_json:JSON.stringify(relationshipRequest)});
    const liveSaved=await call('save_relationship_experiment',{product:'pinechart_shadow',question:'Current shadow relationship',request_json:JSON.stringify({...relationshipRequest,expected_source_sha256:liveRelation.provenance.sha256})});
    assert.match(liveSaved.result.assumptions,/not.*fills/i);
    const stale=await handleMcpMessage({jsonrpc:'2.0',id:8,method:'tools/call',params:{name:'save_relationship_experiment',arguments:{product:'pinechart_shadow_history',question:'Changed history',request_json:JSON.stringify({...relationshipRequest,source:{coin:'#10'},expected_history_sha256:'0'.repeat(64)})}}},server);assert.equal(stale.result.isError,true);
    rmSync(path);const relationshipReplay=await call('replay_relationship_experiment',{id:relationshipSaved.id});assert.equal(relationshipReplay.results_match,true);assert.equal(relationshipReplay.engine_match,true);
    assert.equal((await call('replay_relationship_experiment',{id:liveSaved.id})).results_match,true,'current shadow study also replays after source removal');
    const historyReplay=await call('replay_research_comparison',{id:historySaved.id});assert.equal(historyReplay.results_match,true,'history replays after recordings are removed');assert.equal(historyReplay.engine_match,true);
    const listed=await call('inspect_comparison_observations',{id:historySaved.id,action:'list',limit:2});assert.equal(listed.snapshot_sha256,historySaved.snapshot.sha256);assert.equal(listed.total,6);assert.equal(listed.rows.length,2);
    const first=listed.rows[0],detail=await call('inspect_comparison_observations',{id:historySaved.id,action:'inspect',entity:first.entity,at:first.at});assert.equal(detail.facts.midpoint.status,'available');assert.equal(detail.outcome.status,'unavailable','final sample has no future outcome');
    const later=await handleMcpMessage({jsonrpc:'2.0',id:5,method:'tools/call',params:{name:'inspect_comparison_observations',arguments:{id:historySaved.id,action:'list',evaluated_at:2201}}},server);assert.equal(later.result.isError,true,'inspection cannot move past the saved evaluation');
    const chatEvents=[];let turns=0;await runAgentTurn({toolMap:false,question:'Show saved comparison evidence',tools:server.tools,emit:event=>chatEvents.push(event),modelCall:async({tools})=>{assert.ok(tools.some(item=>item.function.name==='inspect_comparison_observations'),'the chat agent receives the snapshot inspection tool');return ++turns===1?{content:'',tool_calls:[{function:{name:'inspect_comparison_observations',arguments:{id:historySaved.id,action:'inspect',entity:first.entity,at:first.at}}}]}:{content:'Here is the retained evidence.'}}});assert.equal(chatEvents.find(event=>event.type==='evidence')?.data.snapshot_sha256,historySaved.snapshot.sha256,'chat receives the verified snapshot evidence');
    const replay=await call('replay_research_comparison',{id:saved.id});assert.equal(replay.results_match,true);assert.equal(replay.engine_match,true);
  } finally {if(jobs)await jobs.close();rmSync(dir,{recursive:true,force:true});}
});
