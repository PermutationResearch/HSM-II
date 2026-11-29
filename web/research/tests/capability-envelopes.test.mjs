// Capability build (2026-11-08): bulky new payloads reach the model as envelopes that keep what it cites (summaries,
// totals, best rows) and drop what the reader already sees in the card (series rows, trade lists, lending tables).
import test from 'node:test';
import assert from 'node:assert/strict';
import { runAgentTurn as runWithOptions } from '../core/local-research-agent.mjs';
import { withEvidence } from './evidence-fixture.mjs';
const runAgentTurn = withEvidence(runWithOptions);

const tool=(name,result)=>({name,description:'Fixture',inputSchema:{type:'object',properties:{symbol:{type:'string'}}},handler:()=>result});
async function seenBy(name,result){
  let seen,rounds=0;
  await runAgentTurn({question:'Show it',tools:[tool(name,result)],emit:()=>{},modelCall:async({messages})=>{rounds++;if(rounds===1)return {tool_calls:[{function:{name,arguments:{symbol:'BTC'}}}]};seen=messages;return {content:'Shown above.'}}});
  return JSON.parse(seen.find(m=>m.role==='tool').content);
}

test('a 400-row series reaches the model as its summary', async () => {
  const rows=Array.from({length:400},(_,i)=>({time:i*86400,close:100+i}));
  const r=await seenBy('get_series',{kind:'price_series',series_id:'crypto:coinbase:BTC-USD:1d',symbol:'BTC-USD',interval:'1d',rows,summary:{first:{time:0,close:100},last:{time:399*86400,close:499},change_pct:399,points:400},note:'n'});
  assert.equal(r.card_shown,'series chart');
  assert.equal(r.rows,undefined);
  assert.equal(r.summary.last.close,499);
});

test('trades keep totals and the three largest fills; funding keeps current, extremes and venues', async () => {
  const trades=Array.from({length:50},(_,i)=>({time:1000-i,side:i%2?'buy':'sell',price:100,size:1,notional:100+i}));
  const t=await seenBy('get_trades',{kind:'perp_trades',venue:'hyperliquid',symbol:'BTC',trades,buy_notional:1,sell_notional:2,vwap:100,note:'n'});
  assert.equal(t.trades,undefined);
  assert.equal(t.count,50);
  assert.deepEqual(t.largest.map(x=>x.notional),[149,148,147]);
  const history=[0.1,-0.2,0.3].map((rate,i)=>({time:i,rate}));
  const f=await seenBy('get_funding',{kind:'perp_funding',venue:'hyperliquid',symbol:'BTC',history,current:history[2],mean_hourly:0.0667,predicted:[{venue:'Binance',rate:0.1}],note:'n'});
  assert.equal(f.history,undefined);
  assert.deepEqual([f.points,f.min.rate,f.max.rate,f.predicted[0].venue],[3,-0.2,0.3,'Binance']);
});

test('a lending comparison keeps the best rows and the five largest, not all forty', async () => {
  const rows=Array.from({length:40},(_,i)=>({protocol:'Morpho',chain:'ethereum',supply_usd:1e6*(40-i),supply_apy:0.01*i,borrow_apy:0.02,usable:true,flags:[]}));
  const r=await seenBy('compare_lending',{kind:'lending_compare',asset:'USDC',rows,best_supply:rows[39],cheapest_borrow:rows[0],errors:[],note:'n'});
  assert.equal(r.rows,40);
  assert.equal(r.largest.length,5);
  assert.equal(r.best_supply.supply_apy,0.39);
});
