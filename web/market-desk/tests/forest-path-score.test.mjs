import {test} from 'node:test';
import assert from 'node:assert/strict';
import {scoreForestPath} from '../research/forest-path-score.mjs';

test('path scoring keeps repeated conditions and the forest complete-case population',()=>{
  const row=(at,x,y,outcome)=>({entity:'asset',at,facts:{x:{value:x,available_at:at,source:'fixture'},...(y===null?{}:{y:{value:y,available_at:at,source:'fixture'}})},outcome:{value:outcome,end_at:at+1,available_at:at+1}});
  const dataset={product:'fixture',features:[{id:'x'},{id:'y'}],rows:[row(10,2,1,.2),row(20,4,1,-.1),row(31,2,1,.3),row(32,2,null,.4),row(33,4,1,-.2)],outcome:{unit:'change'},costs:{description:'none'},provenance:{source:'fixture'}};
  const settings={features:[{id:'x'},{id:'y'}],holdout_start:30,evaluated_at:100,task:'classification',target:{op:'>',threshold:0}};
  const rule=[{id:'x',op:'>',value:1},{id:'x',op:'<=',value:3},{id:'y',op:'>',value:0}];
  const result=scoreForestPath(dataset,settings,rule);
  assert.equal(result.baseline.train.samples,2);assert.equal(result.baseline.holdout.samples,2);
  assert.equal(result.train.samples,1);assert.equal(result.holdout.samples,1);assert.equal(result.holdout.mean_outcome,.3);assert.equal(result.holdout.positive_rate,1);
  const bounded=scoreForestPath(dataset,{...settings,train_start:20,holdout_end:33,embargo_seconds:2},rule);
  assert.equal(bounded.baseline.train.samples,1);assert.equal(bounded.baseline.holdout.samples,1);assert.equal(bounded.settings.holdout_end,33);
});
