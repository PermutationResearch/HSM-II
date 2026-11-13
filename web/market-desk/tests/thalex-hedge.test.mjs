import test from 'node:test';
import assert from 'node:assert/strict';
import {thalexHedgeTools} from '../research/thalex-hedge.mjs';
const start=1761523200, instrument='BTC-27JUN27-100000-C', option=[[start,0,0,0,8000,0,0,0,.5],[start+3600,0,0,0,8100,0,0,0,.5],[start+7200,0,0,0,8250,0,0,0,.5]],perp=[[start,0,0,0,100000,-3],[start+3600,0,0,0,100200,-2],[start+7200,0,0,0,100500,-1]];
const args={instrument,quantity:1,from:start,to:start+10800,period_hours:1,threshold:0,tolerance:1,cost_bps:10};
const handler=rows=>thalexHedgeTools({markHistory:async n=>n===instrument?{instrument_type:'option',mark:option}:{instrument_type:'perpetual',mark:rows}},{now:()=> (start+20000)*1000})[0].handler;
test('hedge replay accounts for signed price movement, funding and turnover costs',async()=>{const r=await handler(perp)(args), [a,b,c]=r.rows;assert.equal(a.option_pnl_usd,0);assert.equal(c.option_pnl_usd,250);assert.ok(a.hedge_units<0);assert.ok(a.cost_usd>0);assert.ok(Math.abs(b.funding_pnl_usd-a.hedge_units*-2)<1e-9);assert.ok(Math.abs(c.total_pnl_usd-(c.option_pnl_usd+c.hedge_price_pnl_usd+c.funding_pnl_usd-c.cost_usd))<1e-8);assert.match(r.note,/not actual trades/)});
test('rejects incomplete hourly histories and missing cost assumptions',async()=>{await assert.rejects(handler([perp[0],perp[2]])(args),/contains gaps/);await assert.rejects(handler(perp)({...args,cost_bps:undefined}),/explicit cost/)});
