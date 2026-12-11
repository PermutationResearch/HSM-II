import 'node:test'; // Declares the runner these top-level asserts run under, for scripts/ci-suite-inventory.mjs.
import assert from 'node:assert/strict';import {createMacroBoard} from '../sources/macro-board/macro-board.mjs';
import test from 'node:test';

test('reports sourced quotes through a partial outage and refreshes its cache', async () => {
let calls=0,now=100000;const board=createMacroBoard({now:()=>now,fetchImpl:async(_url,options)=>{calls++;const {dex}=JSON.parse(options.body);if(dex==='')throw Error('offline');return {ok:true,json:async()=>[{universe:[{name:'xyz:GOLD'},{name:'xyz:EUR'}]},[{midPx:'120',markPx:'121',prevDayPx:'100',funding:'0.001'},{midPx:'',markPx:'2',prevDayPx:'',funding:''}]]}}});
const a=await board();const gold=a.quotes.find(q=>q.symbol==='xyz:GOLD'),btc=a.quotes.find(q=>q.symbol==='BTC'),eur=a.quotes.find(q=>q.symbol==='xyz:EUR');assert.equal(gold.price,120);assert.ok(Math.abs(gold.change_pct-20)<1e-9);assert.equal(eur.price_basis,'mark');assert.equal(eur.change_pct,null);assert.equal(eur.funding,null);assert.equal(btc.status,'unavailable');assert.equal(btc.price,null);await board();assert.equal(calls,2);now+=30001;await board();assert.equal(calls,4);console.log('macro board: sourced prices, partial outage and cache passed');
});
