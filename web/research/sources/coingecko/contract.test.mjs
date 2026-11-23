import test from 'node:test';
import assert from 'node:assert/strict';
import {createCoinGecko,createTools} from './coingecko.mjs';
const prices={bitcoin:{usd:70000,usd_market_cap:1e12,usd_24h_vol:123,usd_24h_change:-2,last_updated_at:1700000000},ethereum:{usd:3000,last_updated_at:1700000001}};
test('one batch, concurrent coalescing and cache retain original times and isolate mutations',async()=>{
  let count=0,time=1700000010000;const r=createCoinGecko({env:{},now:()=>time,fetchImpl:async(url,options)=>{count++;assert.equal(url.searchParams.get('ids'),'bitcoin,ethereum');assert.equal(url.searchParams.get('include_last_updated_at'),'true');assert.equal(options.redirect,'error');await new Promise(resolve=>setTimeout(resolve,5));return Response.json(prices)}});
  const [a,b]=await Promise.all([r.quotes({ids:['ethereum','bitcoin']}),r.quotes({ids:['bitcoin','ethereum']})]);assert.equal(count,1);a.rows[0].price=0;assert.equal(b.rows[0].price,70000);
  time+=1000;const c=await r.quotes({ids:['ethereum','bitcoin']});assert.equal(c.observed_at,1700000010);assert.equal(c.rows[0].source_as_of,1700000000);assert.equal(c.cache.hit,true);assert.equal(c.units.change_24h_pct,'percent');
  time+=60000;await r.quotes({ids:['ethereum','bitcoin']});assert.equal(count,2);
});
test('keys are headers only; missing and zero prices are explicit',async()=>{
  const r=createCoinGecko({env:{COINGECKO_PRO_API_KEY:'fixture-secret'},fetchImpl:async(url,options)=>{assert.equal(url.hostname,'pro-api.coingecko.com');assert.ok(!url.href.includes('fixture-secret'));assert.equal(options.headers['x-cg-pro-api-key'],'fixture-secret');return Response.json({bitcoin:{usd:0},ethereum:{usd:null}})}});
  const value=await r.quotes({ids:['bitcoin','ethereum']});assert.equal(value.rows[0].price,0);assert.deepEqual(value.missing,['ethereum']);assert.equal(value.partial,true);assert.equal(value.rows[0].source_as_of,null);
});
test('rate limits do not retry or cache errors, and input validation runs before I/O',async()=>{
  let time=0,calls=0;const r=createCoinGecko({env:{},now:()=>time,fetchImpl:async()=>{calls++;return new Response('busy',{status:429,headers:{'retry-after':'2'}})}});
  await assert.rejects(r.quotes({ids:['bitcoin']}),/HTTP 429/);await assert.rejects(r.quotes({ids:['bitcoin']}),/cooling down/);assert.equal(calls,1);time=2001;await assert.rejects(r.quotes({ids:['bitcoin']}),/HTTP 429/);assert.equal(calls,2);
  await assert.rejects(r.quotes({ids:['../../secret']}));await assert.rejects(r.history({id:'bitcoin',days:366}));await assert.rejects(r.quotes({ids:['bitcoin'],currency:'xxx'}));assert.equal(calls,2);
});
test('history converts milliseconds with honest sampling and search is bounded',async()=>{
  const r=createCoinGecko({env:{},fetchImpl:async url=>Response.json(url.pathname.endsWith('/search')?{coins:[{id:'bitcoin',name:'Bitcoin',symbol:'BTC'},{id:'ethereum'}]}:{prices:[[1700000000000,100],[1700000001000,110]]})});
  const h=await r.history({id:'bitcoin'});assert.equal(h.rows[1].time,1700000001);assert.equal(h.source_as_of,1700000001);assert.match(h.note,/not OHLC/);
  const s=await r.search({query:'coin',limit:1});assert.equal(s.rows.length,1);assert.equal(s.partial,true);assert.equal(s.source_as_of,null);
});
test('factory is lazy and bad JSON and oversized responses fail closed',async()=>{
  assert.equal(createTools({fetchImpl:()=>assert.fail('eager I/O')}).length,3);
  for(const raw of ['no json','x'.repeat(4*1024*1024+1)]){const r=createCoinGecko({env:{},fetchImpl:async()=>new Response(raw)});await assert.rejects(r.quotes({ids:['bitcoin']}))}
});
