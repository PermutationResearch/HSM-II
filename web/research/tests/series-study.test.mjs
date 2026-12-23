import test from 'node:test';
import assert from 'node:assert/strict';
import {seriesStudy} from '../core/json-runtime/series-study.mjs';

test('rolling bands use the selected observation window and population deviation',()=>{
  const points=[1,2,3,4].map((value,i)=>({at:i+1,value}));
  const result=seriesStudy(points,{mode:'bands',window:3});
  assert.equal(result[1].mean,undefined);
  assert.equal(result[2].mean,2);
  assert.ok(Math.abs(result[2].upper-(2+2*Math.sqrt(2/3)))<1e-12);
  assert.ok(Math.abs(result[3].lower-(3-2*Math.sqrt(2/3)))<1e-12);
});
test('change and drawdown use the first observation and running peak respectively',()=>{
  const points=[100,120,90,110].map((value,i)=>({at:i+1,value}));
  const change=seriesStudy(points,{mode:'change'}),drawdown=seriesStudy(points,{mode:'drawdown'});
  assert.ok(Math.abs(change[2].value+10)<1e-10);
  assert.ok(Math.abs(drawdown[2].value+25)<1e-10);
  assert.ok(Math.abs(drawdown[3].value+100/12)<1e-10);
});
test('ambiguous, missing and nonpositive observations are not silently fabricated',()=>{
  assert.throws(()=>seriesStudy([{at:1,value:2},{at:1,value:4}]));
  assert.throws(()=>seriesStudy([{at:1,value:null}]));
  assert.throws(()=>seriesStudy([{at:1,value:0}],{mode:'change'}));
});

test('backtest comparison aligns closed equity as steps only inside common history',async()=>{
  const {compareEquity}=await import('../core/json-runtime/series-study.mjs');
  const a=[{time:1,equity:1},{time:3,equity:1.2},{time:6,equity:1.1}],b=[{time:2,equity:1},{time:4,equity:0.9},{time:5,equity:1.05}];
  assert.deepEqual(compareEquity(a,b),[{at:2,value:1,after:1},{at:3,value:1,after:1},{at:3,value:1.2,after:1},{at:4,value:1.2,after:1},{at:4,value:1.2,after:0.9},{at:5,value:1.2,after:0.9},{at:5,value:1.2,after:1.05}]);
});

test('pool yield uses a simple observed APR without compounding',async()=>{
  const {poolYieldProjection}=await import('../core/json-runtime/series-study.mjs');
  assert.equal(poolYieldProjection(1000,36.5,100),100);
  assert.throws(()=>poolYieldProjection(0,20,30));
  assert.throws(()=>poolYieldProjection(1000,NaN,30));
});

test('open-interest payout sums call and put intrinsic values at each strike',async()=>{
  const {optionInterestPayout}=await import('../core/json-runtime/series-study.mjs');
  const rows=[{strike:90,call_oi:2,put_oi:1},{strike:110,call_oi:1,put_oi:3}];
  assert.deepEqual(optionInterestPayout(rows),[[90,60],[110,40]]);
  assert.throws(()=>optionInterestPayout([{strike:90,call_oi:null,put_oi:1}]));
});

test('forecast move scales annual volatility over trading days and optional price',async()=>{
 const {forecastMove}=await import('../core/json-runtime/series-study.mjs');
 const move=forecastMove(0.2,63,100);assert.equal(move.percent,10);assert.equal(move.dollars,10);
 assert.equal(forecastMove(0.2,63).dollars,null);assert.throws(()=>forecastMove(-0.2,63));
});
