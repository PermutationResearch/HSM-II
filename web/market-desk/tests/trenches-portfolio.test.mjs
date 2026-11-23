import assert from 'node:assert/strict';
import { replayTrenchesPortfolio } from '../research/trenches-portfolio.mjs';
import { runWorkspaceTask } from '../research/workspace-task.mjs';

const base=1600000000;
const rows=[
  {at:base+10,end:base+30,notional:60000,pnl:-1000},
  {at:base+20,end:base+40,notional:1000,pnl:100},
  {at:base+30,end:base+50,notional:100000,pnl:1000},
  {at:base+50,end:base+60,notional:1000,pnl:2000},
].map(x=>({entity:'NVDA',at:x.at,facts:{x:{value:1,available_at:x.at,source:'test'}},outcome:{value:x.pnl/x.notional*100,end_at:x.end,available_at:x.end,notional_usd:x.notional,pnl_usd:x.pnl}}));
const dataset={product:'trenches',features:[{id:'x'}],rows,outcome:{unit:'modeled_return_pct'},costs:{description:'modeled'},provenance:{sha256:'a',source_schema:'test'}};
const request={features:[{id:'x'}],split:base,evaluated_at:base+100,alternatives:[{name:'A',rule:[{id:'x',op:'>',value:0}]},{name:'B',rule:[{id:'x',op:'<=',value:0}]}]};
const replay=replayTrenchesPortfolio(dataset,request);
assert.deepEqual(replay.alternatives[0].points.map(p=>p.equity),[100000,99000,101000]);
assert.deepEqual(replay.alternatives[0].points.map(p=>p.drawdown_pct),[0,-1.0000000000000009,0]);
assert.equal(replay.alternatives[0].skipped,2,'overlapping and unaffordable trades are excluded');
assert.equal(replay.alternatives[1].trades,0);
assert.equal(replay.alternatives[0].summary.net_pnl_usd,1000);
assert.ok(Math.abs(replay.alternatives[0].summary.max_drawdown_pct+1)<1e-10);
assert.equal(replay.alternatives[0].summary.profitable_trades,1);
assert.equal(replay.alternatives[1].summary.max_drawdown_pct,null,'no trades do not imply zero risk');
const delayed=structuredClone(dataset);delayed.rows[0].outcome.available_at=base+55;
const delayedReplay=replayTrenchesPortfolio(delayed,request).alternatives[0];
assert.equal(delayedReplay.trades,1,'cash is not reused before the prior outcome is available');
assert.equal(delayedReplay.points[1].at,base+55,'the equity mark is timestamped when evidence is available');
const result=await runWorkspaceTask('trenches','compare',request,{},dataset);
assert.deepEqual(result.portfolio,replay,'saved comparison worker includes the shared-cash replay');
console.log('Trenches shared-cash settled replay passed');
