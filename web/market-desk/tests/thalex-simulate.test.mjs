import test from 'node:test';import assert from 'node:assert/strict';import {thalexSimulationTools} from '../research/thalex-simulate.mjs';
const now=1800000000,inst='BTC-14JAN27-100000-C', market={instruments:async()=>[{instrument_name:inst,type:'option',option_type:'call',strike_price:100000,expiration_timestamp:now+86400*30}],optionsSnapshot:async()=>({[inst]:{forward:100000,iv:.5,mark:6000}})}, run=thalexSimulationTools(market,{now:()=>now*1000})[0].handler, a={legs:[{instrument:inst,quantity:1}],annual_drift_pct:0,annual_volatility_pct:0,paths:100,seed:1,total_cost_usd:25};
test('zero volatility gives exact mark-to-expiry P&L and includes cost',async()=>{const r=await run(a);assert.equal(r.pnl_usd.median,-6025);assert.equal(r.pnl_usd.probability_profit,0);assert.match(r.note,/not forecasts/)});
test('seeded stochastic simulations reproduce, and short legs reverse gross P&L',async()=>{const p={...a,annual_volatility_pct:50,total_cost_usd:0};assert.deepEqual((await run(p)).pnl_usd,(await run(p)).pnl_usd);const s=await run({...p,legs:[{instrument:inst,quantity:-1}]});assert.ok(Math.abs((await run(p)).pnl_usd.mean+s.pnl_usd.mean)<1e-8);await assert.rejects(run({...a,total_cost_usd:undefined}),/explicit/)});

test('different maturities settle each leg using its own forward',async()=>{const put='BTC-14FEB27-100000-P',m={instruments:async()=>[...(await market.instruments()),{instrument_name:put,type:'option',option_type:'put',strike_price:100000,expiration_timestamp:now+86400*60}],optionsSnapshot:async()=>({...await market.optionsSnapshot(),[put]:{forward:90000,iv:.5,mark:7000}})},h=thalexSimulationTools(m,{now:()=>now*1000})[0].handler,r=await h({...a,total_cost_usd:0,legs:[{instrument:inst,quantity:1},{instrument:put,quantity:1}]});assert.equal(r.expiries_at.length,2);assert.equal(r.pnl_usd.median,-3000)});

test('sample paths retain the actual simulated outcomes and the zero-volatility reference',async()=>{
  const result=await run(a);
  assert.ok(result.sample_paths.length>1);
  for(const sample of result.sample_paths){
    assert.equal(sample.pnl_usd,-6025);
    assert.equal(sample.points[0].price_usd,100000);
    assert.equal(sample.points.at(-1).price_usd,100000);
    assert.equal(sample.points.at(-1).time,now+86400*30);
  }
  assert.deepEqual(result.sample_paths,(await run(a)).sample_paths);
  const variable=await run({...a,annual_volatility_pct:50,total_cost_usd:0});
  for(const sample of variable.sample_paths) {
    const expiryPrice=sample.points.at(-1).price_usd;
    assert.ok(Math.abs(sample.pnl_usd-(Math.max(expiryPrice-100000,0)-6000))<1e-8);
  }
});
