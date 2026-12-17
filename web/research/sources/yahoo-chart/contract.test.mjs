import test from 'node:test';
import assert from 'node:assert/strict';
import {createYahooChart} from './yahoo-chart.mjs';
const data={chart:{result:[{meta:{currency:'USD',regularMarketTime:100,regularMarketPrice:12},timestamp:[100],indicators:{quote:[{open:[10],high:[12],low:[9],close:[11],volume:[5]}],adjclose:[{adjclose:[10.5]}]}}]}};
test('Yahoo coalesces identical reads, expires, retains provider and receipt times and returns independent copies',async()=>{
  let calls=0,time=1700000000000;const reader=createYahooChart({now:()=>time,fetchImpl:async()=>{calls++;await new Promise(r=>setTimeout(r,5));return Response.json(data)}});
  const [a,b]=await Promise.all([reader.chart({symbol:'spy'}),reader.chart({symbol:'SPY'})]);assert.equal(calls,1);a.rows[0].close=0;assert.equal(b.rows[0].close,11);
  time+=1000;const c=await reader.chart({symbol:'SPY'});assert.equal(c.cache.hit,true);assert.equal(c.observed_at,1700000000);assert.equal(c.last_time,100);time+=15000;await reader.chart({symbol:'SPY'});assert.equal(calls,2);
});
test('Yahoo failures are never cached',async()=>{
  let calls=0;const reader=createYahooChart({fetchImpl:async()=>{calls++;return new Response('busy',{status:429})}});for(let i=0;i<2;i++)await assert.rejects(reader.chart({symbol:'SPY'}));assert.equal(calls,2);
});
