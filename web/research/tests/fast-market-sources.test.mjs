import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createSeriesDesk} from '../series/series-desk.mjs';
import {createEvidenceStore} from '../core/evidence-store.mjs';
import {createTools as coinTools} from '../sources/coingecko/coingecko.mjs';
import {createTools as yahooTools} from '../sources/yfinance/yfinance.mjs';
import {checkSource} from '../scripts/source.mjs';

test('cached upstream retrieval and quote times survive get_series, not replaced by the harness clock',async()=>{
  const home=mkdtempSync(join(tmpdir(),'series-source-times-'));
  const desk=createSeriesDesk({home,now:()=>1900000000000,readers:{yahoo:async()=>({symbol:'SPY',source:'Yahoo',currency:'USD',observed_at:1700000000,last_time:1699999990,cache:{hit:true},rows:[{time:1699999900,close:100}]})}});
  try{const r=await desk.getSeries({asset:'SPY',kind:'equity'});assert.equal(r.observed_at,1700000000);assert.equal(r.source_as_of,1699999990);assert.equal(r.currency,'USD');assert.equal(r.units.prices,'USD');assert.equal(r.cache.hit,true)}finally{desk.close();rmSync(home,{recursive:true,force:true})}
});
test('registered adapters keep complete timestamped source results behind evidence handles after reopening',async()=>{
  const home=mkdtempSync(join(tmpdir(),'market-source-evidence-'));let evidence;
  try{
    for(const id of ['coingecko','yfinance'])assert.equal((await checkSource(id,{runTests:false})).enabled,true);
    const coin=coinTools({env:{},now:()=>1700000100000,fetchImpl:async()=>Response.json({bitcoin:{usd:42,last_updated_at:1700000000}})}).find(t=>t.name==='get_coingecko_quotes');
    const yahoo=yahooTools({yfinanceRead:async()=>({source:'Yahoo via yfinance',observed_at:1700000100,rows:[{symbol:'SPY',currency:'USD',source_as_of:1700000000,rows:[{time:1699999000,close:100,adj_close:99}]}]})})[0];
    evidence=createEvidenceStore({home});const results=[await coin.handler({ids:['bitcoin']}),await yahoo.handler({symbols:['SPY']})];
    const ids=results.map((payload,i)=>evidence.put({tool:i?'get_yfinance_market_data':'get_coingecko_quotes',payload}));evidence.close();evidence=createEvidenceStore({home});
    for(let i=0;i<ids.length;i++)assert.deepEqual(evidence.get(ids[i]).payload,results[i]);
  }finally{evidence?.close();rmSync(home,{recursive:true,force:true})}
});
