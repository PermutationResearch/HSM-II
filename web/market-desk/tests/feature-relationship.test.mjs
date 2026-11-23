import assert from 'node:assert/strict';
import { featureRelationship } from '../research/feature-relationship.mjs';
import { researchTools } from '../research-mcp.mjs';
const base=1_577_836_800;
const make=(i,x,y)=>({entity:'A',at:base+i*100,facts:{x:{value:x,available_at:base+i*100,source:'fixture'}},outcome:{value:y,end_at:base+i*100+1,available_at:base+i*100+1}});
const dataset={product:'fixture',features:[{id:'x',unit:'units'}],rows:[make(0,1,3),make(1,2,5),make(2,3,7),make(3,4,100)],outcome:{unit:'pct'},costs:{description:'not modeled'},provenance:{sha256:'fixture'}};
const request={feature:{id:'x'},split:base+300,evaluated_at:base+500};
const result=featureRelationship(dataset,request);
assert.equal(result.train.samples,3);assert.equal(result.train.slope,2);assert.equal(result.train.intercept,1);assert.equal(result.train.correlation,1);
assert.equal(result.holdout.samples,1);assert.equal(result.holdout.mse,91**2,'holdout is evaluated with the training line');
assert.deepEqual(result.points.train.rows.map(row=>[row.x,row.y]),[[1,3],[2,5],[3,7]],'training points retain measured feature and outcome pairs');
assert.deepEqual(result.points.holdout.rows.map(row=>[row.x,row.y]),[[4,100]],'holdout points stay separate');
const constant=featureRelationship({...dataset,rows:dataset.rows.map(r=>({...r,facts:{x:{...r.facts.x,value:1}}}))},request);assert.equal(constant.train.slope,null);assert.equal(constant.holdout.mse,null);
assert.throws(()=>featureRelationship(dataset,{...request,split:request.evaluated_at}),/split/i);
for(const tool of researchTools({},{}).filter(tool=>tool.inputSchema?.properties?.action?.enum?.includes('relationship'))) {
  assert.match(tool.description,/relationship.*feature.*split.*evaluated_at/i,`${tool.name} explains the request shape`);
}
