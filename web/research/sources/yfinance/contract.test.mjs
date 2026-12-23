import test from 'node:test';
import assert from 'node:assert/strict';
import {createYfinance,createTools} from './yfinance.mjs';
test('batch uses canonical symbols, exchange-date windows and injected capability only',async()=>{
  let args;const r=createYfinance({now:()=>Date.parse('2026-11-17T12:00:00Z'),yfinanceRead:async a=>{args=a;return {source:'fixture'}}});
  assert.equal((await r.read({symbols:['spy','AAPL','SPY'],start:'2010-01-01',end:'2026-11-17'})).source,'fixture');assert.deepEqual(args,{symbols:['AAPL','SPY'],interval:'1d',start:'2010-01-01',end:'2026-11-17'});
});
test('invalid symbols/dates/ranges and unavailable host fail before fetch',async()=>{
  let calls=0;const r=createYfinance({now:()=>Date.parse('2026-11-17T12:00:00Z'),yfinanceRead:()=>{calls++;throw Error('network')}});
  for(const args of [{symbols:[]},{symbols:['../../secret']},{symbols:['SPY'],start:'2025-02-30'},{symbols:['SPY'],start:'2025-02-01',end:'2025-01-01'},{symbols:['SPY'],interval:'1h',start:'2010-01-01'},{symbols:['SPY'],days:0}])await assert.rejects(r.read(args));assert.equal(calls,0);
  await assert.rejects(createYfinance().read({symbols:['SPY']}),/no yfinance worker/);assert.equal(createTools()[0].annotations.readOnlyHint,true);
});
