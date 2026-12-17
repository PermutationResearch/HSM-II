// The 2026-11-08 review fixes: deferred calls, one lookup per turn, card envelopes, scenario rationale.
import test from 'node:test';
import assert from 'node:assert/strict';
import { runAgentTurn as runWithOptions } from '../core/local-research-agent.mjs';
import { withEvidence } from './evidence-fixture.mjs';
const runAgentTurn = withEvidence(runWithOptions);
import {validateScenario} from '../core/scenario-builder.mjs';

const tool=(name,handler,properties={key:{type:'string'}})=>({name,description:'Fixture',inputSchema:{type:'object',properties},handler});

test('more than four calls in one reply runs the first four and tells the model the rest were deferred', async () => {
  let runs=0,rounds=0,seen;
  const lookup=tool('get_macro_board',()=>{runs++;return {source:'fixture',quotes:[]}});
  await runAgentTurn({question:'Review my rules and watches',tools:[lookup],emit:()=>{},modelCall:async({messages})=>{rounds++;if(rounds===1)return {tool_calls:Array.from({length:6},(_,i)=>({function:{name:'get_macro_board',arguments:{key:`k${i}`}}}))};seen=messages;return {content:'Done.'}}});
  assert.equal(runs,4,'four ran this step');
  assert.ok(seen.some(m=>m.role==='system'&&/deferred and have not run/.test(m.content)&&/k4/.test(m.content)&&/k5/.test(m.content)),'the two others are named as deferred');
});

test('the same lookup twice in a turn runs once and draws one card; the model is told to reuse it', async () => {
  let runs=0,rounds=0,seen;const events=[];
  const book=tool('get_backpack_depth',()=>{runs++;return {kind:'backpack_book',source:'fixture',symbol:'BTC_USDC_PERP',observed_at:1,best_bid:100,best_ask:101,bids:[[100,1],[99,2]],asks:[[101,1],[102,3]],note:'Fixture'}},{symbol:{type:'string'}});
  await runAgentTurn({question:'Show the BTC book',tools:[book],emit:e=>events.push(e),modelCall:async({messages})=>{rounds++;if(rounds<=2)return {tool_calls:[{function:{name:'get_backpack_depth',arguments:{symbol:'BTC_USDC_PERP'}}},{function:{name:'get_backpack_depth',arguments:{symbol:'BTC_USDC_PERP'}}}]};seen=messages;return {content:'Shown above.'}}});
  assert.equal(runs,1,'one lookup across two steps and a same-step repeat');
  assert.equal(events.filter(e=>e.type==='book').length,1,'one card');
  assert.ok(seen.some(m=>m.role==='system'&&/already made in this turn/.test(m.content)),'the repeat is explained to the model');
});

test('an order book reaches the model as a citation envelope, without its levels', async () => {
  let seen;let rounds=0;
  const book=tool('get_backpack_depth',()=>({kind:'backpack_book',source:'fixture',symbol:'BTC_USDC_PERP',observed_at:1,best_bid:100,best_ask:101,bids:[[100,1.5],[99,2]],asks:[[101,1],[102,3]],note:'Fixture'}),{symbol:{type:'string'}});
  await runAgentTurn({question:'Show the BTC book',tools:[book],emit:()=>{},modelCall:async({messages})=>{rounds++;if(rounds===1)return {tool_calls:[{function:{name:'get_backpack_depth',arguments:{symbol:'BTC_USDC_PERP'}}}]};seen=messages;return {content:'Shown above.'}}});
  const result=JSON.parse(seen.find(m=>m.role==='tool').content);
  assert.equal(result.card_shown,'order book');
  assert.equal(result.bids,undefined,'no bid levels');
  assert.equal(result.asks,undefined,'no ask levels');
  assert.deepEqual([result.best_bid,result.best_ask,result.spread,result.bid_size_total,result.ask_size_total,result.bid_levels],[100,101,1,3.5,4,2]);
  assert.match(result.display,/never restate the card as a table/);
  assert.ok(!JSON.stringify(result.numeric_references||[]).includes('bids['),'no reference points at a level the model never received');
});

test('a scenario branch keeps its rationale: the condition and what invalidates it', () => {
  const plan=validateScenario({name:'Fed',event:'Next meeting',budget:10000,branches:[
    {outcome:'Cut',instrument:'BTC',side:'long',allocation:4000,leverage:1,take_pct:8,stop_pct:4,rationale:'Long if the cut lands; invalid below the pre-meeting low.'},
    {outcome:'Hold',instrument:'BTC',side:'no_trade',allocation:0,leverage:1,take_pct:0,stop_pct:0,rationale:'No edge if priced in.'}]});
  assert.equal(plan.branches[0].rationale,'Long if the cut lands; invalid below the pre-meeting low.');
  assert.equal(plan.branches[1].rationale,'No edge if priced in.');
  const long=validateScenario({name:'x',event:'y',budget:1,branches:[{outcome:'a',instrument:'b',side:'long',allocation:1,leverage:1,take_pct:1,stop_pct:1,rationale:'r'.repeat(161)},{outcome:'c',instrument:'d',side:'no_trade',allocation:0,leverage:1,take_pct:0,stop_pct:0}]});
  assert.equal(long.branches[0].rationale,undefined,'an over-long rationale is dropped, not truncated into a different claim');
});
