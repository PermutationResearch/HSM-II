import {test} from 'node:test';import assert from 'node:assert/strict';
import {researchReporting,screenResearchClaims,withRetainedResearchReporting} from '../research/research-reporting.mjs';
const snapshot={id:'a'.repeat(64),product:'thelma',dataset:{rows:[{at:10},{at:20},{at:40}],provenance:{sha256:'b'.repeat(64)},outcome:{unit:'percent',description:'Raw return'},costs:{description:'Not modeled',source:'Fixture'}},engine:{sha256:'c'.repeat(64)},source:{symbol:'ONE'}};
const reads=[{tool:'research_workspace',payload:{}}];
test('reporting uses retained counts, cutoff, source, units and exclusions without inventing costs or regimes',()=>{
 const r=researchReporting({coverage:{input:3,outcome_eligible:2,joint:{feature_complete:1},exclusion_reasons:{pending_outcome:1}}},snapshot,{evaluated_at:30,split:15});
 assert.deepEqual(r.observation_window,{from:10,to:20});assert.equal(r.outcome_known_cutoff,30);assert.equal(r.samples.outcomes_known,2);assert.equal(r.samples.feature_complete,1);
 assert.equal(r.costs.description,'Not modeled');assert.equal(r.regimes.count,null);assert.equal(r.performance.qualified,false);assert.equal(r.outcome.unit,'percent');assert.equal(r.exclusions.pending_outcome,1);assert.equal(r.splits.split,15);
 const missing=researchReporting({}, {...snapshot,dataset:{rows:[]}},{});assert.equal(missing.costs.status,'unavailable');assert.equal(missing.outcome_known_cutoff,null);assert.equal(missing.samples.outcomes_known,null);
});
test('unqualified workspace output cannot assert alpha, edge or benchmark outperformance',()=>{
 for(const text of ['This strategy generates alpha.','It has a predictive edge.','It outperforms the benchmark.','Alpha is positive.','Without modeled costs, this strategy delivers alpha.','No alpha was measured, but this strategy has an edge.']){
  const result=screenResearchClaims(text,reads);assert.ok(result.withheld>0,text);assert.match(result.text,/statement was withheld/);
 }
});
test('descriptive figures, explicit denials and technical labels survive the producer guard',()=>{
 for(const text of ['The mean raw return is -1.782%. This is not evidence of strategy alpha.','There is no proven predictive edge.','This is not evidence of strategy **alpha**.','**Alpha** is not yet established.','These results do not outperform the benchmark.','These figures do not establish strategy alpha.','Alpha is not yet established.','The alpha intercept is an estimated coefficient.','The label is at the edge of the chart.'])assert.equal(screenResearchClaims(text,reads).text,text,text);
 assert.equal(screenResearchClaims('Explain alpha.',[]).text,'Explain alpha.','unrelated explanatory turns are unchanged');
});

test('reopened workspace evidence keeps its frozen value and receives the same code-filled research basis',async()=>{
 const payload={coverage:{input:3,outcome_eligible:2},snapshot:{id:snapshot.id}},args={request_json:JSON.stringify({evaluated_at:30})};
 const evidence={get:()=>({tool:'research_workspace',args,payload})},zoom={name:'zoom_evidence',handler:()=>({kind:'evidence_zoom',tool:'research_workspace',path:'',value:payload})};
 const [wrapped]=withRetainedResearchReporting([zoom],{evidence,snapshot:id=>{assert.equal(id,snapshot.id);return snapshot}}),result=await wrapped.handler({evidence_id:'ev_1111111111111111'});
 assert.equal(result.value,payload);assert.equal(payload.research_report,undefined);assert.equal(result.research_report.samples.outcomes_known,2);assert.equal(result.research_report.outcome_known_cutoff,30);
 assert.ok(screenResearchClaims('This strategy has an edge.',[{tool:'zoom_evidence',payload:result}]).withheld>0);
 const unrelated={...zoom,handler:()=>({kind:'evidence_zoom',tool:'get_funding',value:{current:1}})};
 const [pass]=withRetainedResearchReporting([unrelated],{evidence:{get:()=>{throw Error('not used')}},snapshot:()=>null});assert.equal((await pass.handler({})).research_report,undefined);
});
