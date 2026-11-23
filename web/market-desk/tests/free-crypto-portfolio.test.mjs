import {test} from 'node:test';
import assert from 'node:assert/strict';
import {replayFreeCryptoPortfolio} from '../research/free-crypto-portfolio.mjs';
const at=1577836800,day=86400;
const dataset=()=>({schema:'research-dataset/v1',product:'free_crypto',features:[{id:'x',unit:'count'}],outcome:{unit:'daily_return_pct'},costs:{description:'No execution model'},provenance:{source_schema:'coinmetrics-community'},rows:[10,-10,5].map((value,i)=>({entity:'btc:segment:1',at:at+i*day,facts:{x:{value:i<2?1:0,available_at:at+i*day,source:'fixture'}},outcome:{value,end_at:at+(i+1)*day,available_at:at+(i+1)*day}}))});
const settings={features:[{id:'x'}],rule:[{id:'x',op:'>',value:.5}],split:at,evaluated_at:at+4*day,initial_cash_usd:100,fee_bps:100};
test('long-or-cash replay compounds consecutive returns and charges both sides',()=>{
 const result=replayFreeCryptoPortfolio(dataset(),settings),strategy=result.strategies[0],benchmark=result.strategies[1];
 assert.equal(result.points.length,4);assert.ok(Math.abs(strategy.final_equity-100*.99*1.1*.9*.99)<1e-9);assert.ok(Math.abs(benchmark.final_equity-100*.99*1.1*.9*1.05*.99)<1e-9);assert.equal(strategy.trades,2);assert.equal(benchmark.trades,2);assert.match(result.note,/modeled|assum/i);
});
test('missing features, gaps and duplicated times do not yield a simulated curve',()=>{
 const missing=dataset();missing.rows[1].facts.x.value=null;assert.throws(()=>replayFreeCryptoPortfolio(missing,settings),/feature/i);
 const gap=dataset();gap.rows.splice(1,1);assert.throws(()=>replayFreeCryptoPortfolio(gap,settings),/consecutive|gap/i);
 const duplicate=dataset();duplicate.rows.push(structuredClone(duplicate.rows[0]));assert.throws(()=>replayFreeCryptoPortfolio(duplicate,settings),/duplicate|consecutive/i);
});
