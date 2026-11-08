import {test} from 'node:test';
import assert from 'node:assert/strict';
import {polymarketRuleVisual} from '../research/polymarket-rule-visual.mjs';

test('forward monitor explains unavailable states and formats recorded times',()=>{
 const report={product:'polymarket_watch_rules',checked_at:1700000000,signals:[
  {name:'Missing input',status:'input_unavailable',latest:{at:1699999700,firing:true},input_sampling:{last_attempt_at:1700000000,missing_features:['spread']},forward:{samples:0}},
  {name:'Stale',status:'observation_stale',latest:{at:1699998000,firing:false},observation_freshness:{age_seconds:2000,threshold_seconds:900},forward:{samples:2,mean:.01}},
  {name:'Retired',status:'watch_retired',forward:{samples:0}},
  {name:'Healthy',status:'ok',latest:{at:1699999700,firing:true},forward:{samples:1,mean:0}}
 ]};
 const visual=polymarketRuleVisual(report),[missing,stale,retired,healthy]=visual.grid.records;
 assert.equal(missing.current,'Unavailable');assert.match(missing.status,/spread/);assert.match(missing.status,/2023-11-14T22:13:20Z/);assert.equal(missing.last_at,'2023-11-14T22:08:20Z');
 assert.match(stale.status,/2,000/);assert.match(stale.status,/900/);assert.equal(stale.current,'Unavailable');assert.match(retired.status,/retired/i);assert.equal(healthy.current,'Firing');assert.equal(healthy.status,'Current');
});
