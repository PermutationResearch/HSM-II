import test from 'node:test';import assert from 'node:assert/strict';import {thalexCarryGridTools,historyPages} from '../research/thalex-carry-grid.mjs';import {shapeOf} from '../../research/core/json-runtime/shape-visual.mjs';
const t=1761523200,step=3600, names=['BTC-PERPETUAL','BTC-27JUN27'];let indexes=0,marks=0;
const bars=(price,amount)=>Array.from({length:4},(_,i)=>[t+i*step,0,0,0,price+i*10,amount]);
const page=(rows,from,to)=>rows.filter(x=>x[0]>=from&&x[0]<=to).slice(-2);
const api={indexHistory:async(n,r,from,to)=>{indexes++;return {index:page(bars(100000,0),from,to)}},markHistory:async(n,r,from,to)=>{marks++;return {instrument_type:n.includes('PERPETUAL')?'perpetual':'future',mark:page(bars(n.includes('PERPETUAL')?100100:100200,-1),from,to)}}};
test('carry grid paginates, shares the index and yields an evidence-backed heatmap',async()=>{const run=thalexCarryGridTools(api,{now:()=> (t+20000)*1000})[0].handler,r=await run({instruments:names,from:t,to:t+4*step,resolution:'1h',metric:'basis_pct'});assert.equal(r.rows.length,8);assert.equal(indexes,2);assert.equal(marks,4);assert.equal(r.missing_intervals[0].count,0);assert.ok(Math.abs(r.rows[0].basis_pct-.1)<1e-9);assert.equal(shapeOf(r.rows).visual.kind,'heatmap')});


test('history pagination stops when no earlier aligned bar can fit the requested start',async()=>{let calls=0;const from=1794006275,first=1794009600;const result=await historyPages(async(_name,_resolution,_from,end)=>{calls++;if(end<first)throw Error('unnecessary empty range');return {instrument_type:'option',mark:[[first,0,0,0,100]]}},'mark','BTC-C','1h',from,first+3600);assert.equal(calls,1);assert.equal(result.mark.length,1);await assert.rejects(historyPages(async()=>({}), 'mark','BTC-C','1h',from,first+3600),/no data rows/);});
