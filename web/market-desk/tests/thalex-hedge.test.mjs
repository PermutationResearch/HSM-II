import test from 'node:test';
import assert from 'node:assert/strict';
import {thalexHedgeTools} from '../research/thalex-hedge.mjs';
const start=1761523200, instrument='BTC-27JUN27-100000-C', option=[[start,0,0,0,8000,0,0,0,.5],[start+3600,0,0,0,8100,0,0,0,.5],[start+7200,0,0,0,8250,0,0,0,.5]],perp=[[start,0,0,0,100000,-3],[start+3600,0,0,0,100200,-2],[start+7200,0,0,0,100500,-1]];
const args={instrument,quantity:1,from:start,to:start+10800,period_hours:1,threshold:0,tolerance:1,cost_bps:10};
const handler=rows=>thalexHedgeTools({markHistory:async n=>n===instrument?{instrument_type:'option',mark:option}:{instrument_type:'perpetual',mark:rows}},{now:()=> (start+20000)*1000})[0].handler;
test('hedge replay accounts for signed price movement, funding and turnover costs',async()=>{const r=await handler(perp)(args), [a,b,c]=r.rows;assert.equal(a.option_pnl_usd,0);assert.equal(c.option_pnl_usd,250);assert.ok(a.hedge_units<0);assert.ok(a.cost_usd>0);assert.ok(Math.abs(b.funding_pnl_usd-a.hedge_units*-2)<1e-9);assert.ok(Math.abs(c.total_pnl_usd-(c.option_pnl_usd+c.hedge_price_pnl_usd+c.funding_pnl_usd-c.cost_usd))<1e-8);assert.match(r.note,/not actual trades/)});
test('rejects incomplete hourly histories and missing cost assumptions',async()=>{await assert.rejects(handler([perp[0],perp[2]])(args),/contains gaps/);await assert.rejects(handler(perp)({...args,cost_bps:undefined}),/explicit cost/)});

test('hedges the combined delta and sums signed option P&L for a multi-leg position', async()=>{
  const put='BTC-27JUN27-100000-P', putMarks=[[start,0,0,0,7000,0,0,0,.5],[start+3600,0,0,0,6900,0,0,0,.5],[start+7200,0,0,0,6800,0,0,0,.5]];
  const tools=thalexHedgeTools({markHistory:async name=>name===instrument?{instrument_type:'option',mark:option}:name===put?{instrument_type:'option',mark:putMarks}:{instrument_type:'perpetual',mark:perp}},{now:()=>(start+20000)*1000});
  const call=tools[0].handler, {instrument:_,quantity:__,...settings}=args, legs=[{instrument,quantity:2},{instrument:put,quantity:-1}];
  const result=await call({...settings,legs}), singleCall=await call({...settings,instrument,quantity:2}), singlePut=await call({...settings,instrument:put,quantity:-1});
  assert.deepEqual(result.legs,legs);
  for(let i=0;i<result.rows.length;i++){
    assert.ok(Math.abs(result.rows[i].option_delta-singleCall.rows[i].option_delta-singlePut.rows[i].option_delta)<1e-12,'position delta is the sum of leg deltas');
    assert.ok(Math.abs(result.rows[i].option_pnl_usd-singleCall.rows[i].option_pnl_usd-singlePut.rows[i].option_pnl_usd)<1e-9,'position option P&L sums signed leg mark changes');
  }
  assert.equal(result.summary.option_pnl_usd,700);
  assert.equal(result.rows[0].option_iv_pct,null,'a position does not have a single option IV');
  assert.ok(Math.abs(result.rows[0].hedge_units+result.rows[0].option_delta)<1e-12,'the combined position gets one hedge');
});

test('multi-leg replay refuses missing leg bars, mixed underlyings, duplicate legs and ambiguous inputs',async()=>{
  const put='BTC-27JUN27-100000-P', missing=[option[0],option[2]], {instrument:_,quantity:__,...settings}=args;
  const run=thalexHedgeTools({markHistory:async name=>name===instrument?{instrument_type:'option',mark:option}:name===put?{instrument_type:'option',mark:missing}:{instrument_type:'perpetual',mark:perp}},{now:()=>(start+20000)*1000})[0].handler;
  await assert.rejects(run({...settings,legs:[{instrument,quantity:1},{instrument:put,quantity:1}]}),/contains gaps/);
  await assert.rejects(run({...settings,legs:[{instrument,quantity:1},{instrument:'ETH-27JUN27-3000-P',quantity:1}]}),/same underlying/);
  await assert.rejects(run({...settings,legs:[{instrument,quantity:1},{instrument,quantity:-1}]}),/distinct/);
  await assert.rejects(run({...args,legs:[{instrument,quantity:1}]}),/either/i);
});
