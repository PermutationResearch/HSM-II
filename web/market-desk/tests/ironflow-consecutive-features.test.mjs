import {test} from 'node:test';
import assert from 'node:assert/strict';
import {deriveConsecutiveFlow} from '../research/ironflow-consecutive-features.mjs';
import {runWorkspaceTask} from '../research/workspace-task.mjs';

test('consecutive-minute flow averages reset after gaps and unavailable facts',()=>{
 const row=(at,value,available_at=at)=>({entity:'#10',at,facts:{taker_flow_imbalance:{value,available_at,source:'fills'}},outcome:{value:null}});
 const input={schema:'research-dataset/v1',product:'ironflow_hip4',features:[{id:'taker_flow_imbalance',unit:'dimensionless'}],provenance:{coin:'#10',source_schema:'ironflow-hyperliquid-outcomes/fills'},source_coverage:{coin:'#10'},rows:[row(60,.2),row(120,.4),row(180,.6),row(300,.5),row(360,.7,420),row(420,.8),row(480,.4),row(540,.3)]};
 const original=structuredClone(input),result=deriveConsecutiveFlow(input,[3]);
 assert.deepEqual(input,original,'source remains unchanged');
 const facts=result.rows.map(row=>row.facts.taker_flow_imbalance_sma_3m);
 assert.deepEqual(facts.map(f=>f.value===null?null:Number(f.value.toFixed(8))),[null,null,.4,null,null,null,null,.5]);
 assert.equal(facts[2].available_at,180);assert.equal(facts[7].available_at,540);
 assert.match(result.provenance.derived_features.input_dataset_sha256,/^[a-f0-9]{64}$/);assert.equal(result.features.at(-1).unit,'dimensionless');
 assert.throws(()=>deriveConsecutiveFlow({...input,rows:[input.rows[0],input.rows[0]]},[3]),/ordered|duplicate/i);
 assert.throws(()=>deriveConsecutiveFlow(input,[3,3]),/windows/i);
});

test('derived consecutive features work in the research data check',async()=>{
 const row=(at,value)=>({entity:'#10',at,facts:{taker_flow_imbalance:{value,available_at:at,source:'fills'}},outcome:{value:.1,end_at:at+60,available_at:at+60}});
 const dataset={schema:'research-dataset/v1',product:'ironflow_hip4',features:[{id:'taker_flow_imbalance',unit:'dimensionless'}],provenance:{coin:'#10',source_schema:'ironflow-hyperliquid-outcomes/fills'},source_coverage:{coin:'#10'},outcome:{unit:'gross_price_change_pct'},costs:{description:'No fills or costs'},rows:[row(60,.2),row(120,.4),row(180,.6),row(300,.5)]};
 const result=await runWorkspaceTask('ironflow_hip4','check',{features:[{id:'taker_flow_imbalance_sma_3m'}],evaluated_at:400},{},deriveConsecutiveFlow(dataset,[3]));
 assert.equal(result.coverage.features.taker_flow_imbalance_sma_3m.available,1);assert.equal(result.coverage.features.taker_flow_imbalance_sma_3m.missing,3);assert.equal(result.coverage.joint.complete_with_outcomes,1);
});
