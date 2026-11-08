import {test} from 'node:test';
import assert from 'node:assert/strict';
import {normalizeDataset} from '../research/common-engine.mjs';
import {thresholdFoldEvidence,thresholdFoldObservations} from '../research/threshold-fold-evidence.mjs';

test('fold baseline excludes late or missing inputs and outcomes unavailable by fold end',()=>{
 const base=1577836800,iso=n=>new Date(n*1000).toISOString();
 const decision=(i,value,availability=0,outcomeAt=20)=>({symbol:'X',decision_at:iso(base+i*100),factors:value===null?{}:{x:{value,available_at:iso(base+i*100+availability),source:'fixture'}},outcome:{return_pct:i,benchmark_return_pct:0,horizon_end:iso(base+i*100+20),observed_at:iso(base+i*100+outcomeAt),benchmark_observed_at:iso(base+i*100+outcomeAt)}});
 const dataset=normalizeDataset('thelma',{decisions:[decision(0,0),decision(1,1),decision(2,2),decision(3,null),decision(4,4,1),decision(5,5,0,120)]});
 const result={schema:'research-optimization/v1',settings:{features:[{id:'x'}],evaluated_at:base+1000},candidates:[{folds:[{start:base+100,end:base+600,rule:[{id:'x',op:'>',value:1}],validation:{samples:1,mean:2,positive_rate:1}}]}]};
 const evidence=thresholdFoldEvidence(dataset,result),row=evidence.rows[0];assert.deepEqual(row.selected,{samples:1,mean:2,positive_rate:1});assert.deepEqual(row.baseline,{samples:2,mean:1.5,positive_rate:1});
 const incorrect=structuredClone(result);incorrect.candidates[0].folds[0].validation.mean=99;assert.throws(()=>thresholdFoldEvidence(dataset,incorrect),/do not match/,'saved statistics must agree with retained data');
 assert.throws(()=>thresholdFoldObservations(dataset,incorrect,{rank:1,fold_index:0}),/do not match/,'requested fold must still match the saved statistics');
 const unrelated=structuredClone(result);unrelated.candidates.push({folds:[{start:base+100,end:base+600,rule:[{id:'x',op:'>',value:1}],validation:{samples:999,mean:99,positive_rate:1}}]});
 const page=thresholdFoldObservations(dataset,unrelated,{rank:1,fold_index:0});assert.equal(page.total,2);assert.equal(page.total_selected,1);assert.deepEqual(page.rows.map(row=>row.at),[base+100,base+200]);
});
