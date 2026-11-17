import test from 'node:test';
import assert from 'node:assert/strict';
import {createMeteora,createTools} from './meteora.mjs';
const address = '5rCf1DM8LjKTw4YqhnoLcngyZYeNnQqztScTogYHAS6';
const fixture = {address,name:'SOL-USDC',token_x:{address:'So11111111111111111111111111111111111111112',symbol:'SOL'},token_y:{symbol:'USDC'},tvl:1000,volume:{'24h':2000},fees:{'24h':'4'},apr:0.4,apy:329.1,pool_config:{base_fee_pct:0.04,bin_step:4},is_blacklisted:false};
const page = (rows=[fixture],extra={}) => ({total:26,pages:3,current_page:1,page_size:10,data:rows,...extra});
const reader = (data,extra={}) => createMeteora({fetchImpl:async()=>Response.json(data), now:()=>Date.parse('2026-11-17T00:00:00Z'),...extra});

test('search is one bounded ranked page with exact provenance and no invented quote time or yield',async()=>{
  let request;
  const r = await reader(page(),{fetchImpl:async(url,options)=>{request={url,options};return Response.json(page())}}).search({query:'SOL-USDC'});
  assert.equal(request.url.origin,'https://dlmm.datapi.meteora.ag'); assert.equal(request.url.searchParams.get('filter_by'),'is_blacklisted=false');
  assert.equal(request.url.searchParams.get('page_size'),'10'); assert.equal(request.options.redirect,'error'); assert.ok(request.options.signal);
  assert.equal(r.rows[0].tvl,1000); assert.equal(r.rows[0].fees_24h,4); assert.equal(r.rows[0].base_fee_pct,0.04);
  assert.equal(r.next_page,2);assert.equal(r.partial,true);assert.equal(r.total_matching_pools,26);
  assert.equal(r.source_as_of,null);assert.equal(r.fetched_at,'2026-11-17T00:00:00.000Z');assert.match(r.source_sha256,/^[a-f0-9]{64}$/);
  assert.equal(r.rows[0].apr,undefined);assert.match(r.note,/not executable liquidity, USD-verified measurements or net LP profit/);
});
test('missing, blank, boolean and nonfinite measurements remain null; genuine zero survives',async()=>{
  const r=await reader({...fixture,tvl:null,volume:{'24h':''},fees:{'24h':false},pool_config:{base_fee_pct:0,bin_step:Infinity}}).pool({address});
  assert.equal(r.rows[0].tvl,null);assert.equal(r.rows[0].volume_24h,null);assert.equal(r.rows[0].fees_24h,null);assert.equal(r.rows[0].bin_step,null);assert.equal(r.rows[0].base_fee_pct,0);
});
test('bad input fails before any network request',async()=>{
  let calls=0;const r=createMeteora({fetchImpl:()=>{calls++;throw Error('network must not run')}});
  for (const args of [{page:0},{limit:26},{limit:1.5},{query:'x'.repeat(121)},{sort:'apr'}]) await assert.rejects(r.search(args));
  await assert.rejects(r.pool({address:'../../wallet'}));assert.equal(calls,0);
});
test('pagination contract drift and wrong identities fail; an empty matching page is explicit',async()=>{
  for (const change of [{current_page:2},{page_size:1000},{data:{}},{data:[{name:'fake'}]},{total:null}]) await assert.rejects(reader(page([],change)).search());
  await assert.rejects(reader({...fixture,address:'11111111111111111111111111111111'}).pool({address}),/different pool/);
  const empty=await reader(page([],{total:0,pages:0})).search();assert.deepEqual(empty.rows,[]);assert.equal(empty.next_page,null);
});
test('HTTP failures, malformed JSON and oversized responses cannot turn into empty successes',async()=>{
  await assert.rejects(reader(null,{fetchImpl:async()=>new Response('busy',{status:429})}).search(),/HTTP 429/);
  await assert.rejects(reader(null,{fetchImpl:async()=>new Response('not json')}).search());
  await assert.rejects(reader(null,{fetchImpl:async()=>new Response('x'.repeat(1024*1024+1))}).search(),/exceeded 1 MiB/);
});
test('factories do no I/O and describe public, read-only bounded tools',()=>{
  const tools=createTools({fetchImpl:()=>assert.fail('eager network')});assert.equal(tools.length,2);
  for (const t of tools){assert.equal(t.annotations.readOnlyHint,true);assert.equal(t.annotations.openWorldHint,true);assert.equal(t.inputSchema.additionalProperties,false)}
});
