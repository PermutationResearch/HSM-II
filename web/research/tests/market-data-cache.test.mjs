// Reuse before refetch (brief §14): Polymarket metadata is reused for two minutes and its hourly price history for five,
// with the observed_at of the read that fetched it; books stay live at 15 s.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createMarketData } from '../sources/market-data/market-data.mjs';

function fixture() {
  let clock = 1_800_000_000_000;
  const fetched = [];
  const bodies = { 'gamma-api': { events: [] }, 'prices-history': { history: [{ t: 1_799_990_000, p: 0.5 }] }, book: { bids: [], asks: [], timestamp: '1800000000000' } };
  const fetchImpl = async url => { fetched.push(String(url)); const key = Object.keys(bodies).find(k => String(url).includes(k)); return new Response(JSON.stringify(bodies[key])); };
  return { data: createMarketData({ fetchImpl, now: () => clock }), fetched, advance: ms => { clock += ms; } };
}
const count = (list, part) => list.filter(u => u.includes(part)).length;

test('market metadata is reused for two minutes and keeps the observed_at of its read', async () => {
  const f = fixture();
  const first = await f.data.searchPolymarket({ query: 'btc' });f.advance(90_000);
  const again = await f.data.searchPolymarket({ query: 'btc' });
  assert.equal(count(f.fetched, 'gamma-api'), 1, 'no second request inside two minutes');
  assert.equal(again.observed_at, first.observed_at, 'the reused answer says when it was read');
  f.advance(31_000);await f.data.searchPolymarket({ query: 'btc' });
  assert.equal(count(f.fetched, 'gamma-api'), 2, 'refetched after two minutes');
});

test('hourly price history is reused for five minutes; a book is live after 15 s', async () => {
  const f = fixture();
  await f.data.polymarketHistory({ token_id: '123' });f.advance(240_000);await f.data.polymarketHistory({ token_id: '123' });
  assert.equal(count(f.fetched, 'prices-history'), 1);
  await f.data.polymarketBook({ token_id: '123' }).catch(() => {});f.advance(16_000);await f.data.polymarketBook({ token_id: '123' }).catch(() => {});
  assert.equal(count(f.fetched, '/book'), 2, 'books are never held past 15 s');
});

test('oversized search retrieves bounded optimized results and matching market details', async () => {
 const calls=[],full={slug:'market-a',question:'Event A?',closed:false,outcomes:'["Yes","No"]',outcomePrices:'["0.7","0.3"]',clobTokenIds:'["123","456"]',description:'Full rules',endDate:'2026-12-01'};
 const fetchImpl=async raw=>{const u=new URL(raw);calls.push(u);if(u.pathname==='/public-search'&&!u.searchParams.has('optimized'))return new Response(JSON.stringify({padding:'x'.repeat(2_000_100)}));if(u.pathname==='/public-search')return new Response(JSON.stringify({events:[{title:'Event A',slug:'event-a',closed:false,markets:[{slug:'market-a',question:'Event A?',closed:false,outcomes:['Yes','No'],outcomePrices:['0.7','0.3']},{slug:'missing',question:'Missing?',closed:false,outcomes:['Yes'],outcomePrices:['0.4']}]},{title:'Closed',closed:true,markets:[]}]}));if(u.pathname==='/markets')return new Response(JSON.stringify(u.searchParams.get('slug')==='market-a'?[full]:[]));throw Error('Unexpected request')};
 const result=await createMarketData({fetchImpl}).searchPolymarket({query:'Event A',limit:5});
 assert.equal(result.events.length,1);assert.equal(result.events[0].markets[0].outcomes[0].token_id,'123');assert.equal(result.events[0].markets[0].resolution_rules,'Full rules');
 assert.equal(result.events[0].markets[1].outcomes[0].token_id,null);assert.match(result.note,/1 market.*details unavailable/i);assert.equal(calls.filter(u=>u.pathname==='/markets').length,2);assert.ok(calls.some(u=>u.searchParams.get('optimized')==='true'));
});

test('oversized optimized search reduces its requested page and discloses incomplete results', async () => {
 const limits=[];const fetchImpl=async raw=>{const u=new URL(raw);if(u.pathname==='/markets')return new Response('[]');limits.push([u.searchParams.get('optimized'),u.searchParams.get('limit_per_type')]);if(!u.searchParams.has('optimized')||u.searchParams.get('limit_per_type')!=='1')return new Response(JSON.stringify({padding:'x'.repeat(2_000_100)}));return new Response(JSON.stringify({events:[{title:'A',closed:false,markets:[{slug:'a',question:'A?',closed:false,outcomes:['Yes'],outcomePrices:['0.5']}]}]}))};
 const result=await createMarketData({fetchImpl}).searchPolymarket({query:'A',limit:5});assert.deepEqual(limits,[[null,'5'],['true','5'],['true','1']]);assert.match(result.note,/reduced to one provider result/);assert.match(result.note,/1 market.*details unavailable/);
});

test('recorded venue snapshots can disable multi-request fallback to retain provenance',async()=>{
 let calls=0;const fetchImpl=async()=>{calls++;return new Response(JSON.stringify({padding:'x'.repeat(2_000_100)}))};
 await assert.rejects(createMarketData({fetchImpl,optimizedFallback:false}).searchPolymarket({query:'BTC'}),/exceeded the size limit/);assert.equal(calls,1);
});

test('fallback limits detail requests and reports omitted contract details',async()=>{
 let details=0;const mk=i=>({slug:`m${i}`,question:`M${i}?`,closed:false,outcomes:['Yes'],outcomePrices:['0.5']});
 const fetchImpl=async raw=>{const u=new URL(raw);if(u.pathname==='/markets'){details++;return new Response('[]')}if(!u.searchParams.has('optimized'))return new Response(JSON.stringify({padding:'x'.repeat(2_000_100)}));return new Response(JSON.stringify({events:Array.from({length:4},(_,i)=>({title:`E${i}`,closed:false,markets:Array.from({length:8},(_,j)=>mk(i*8+j))}))}))};
 const result=await createMarketData({fetchImpl}).searchPolymarket({query:'many',limit:4});assert.equal(details,16);assert.equal(result.events.reduce((n,e)=>n+e.markets.length,0),32);assert.match(result.note,/32 markets had details unavailable/);
});
