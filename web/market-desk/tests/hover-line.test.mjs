// The hover card's price line (research/polymarket-history-action.mjs hoverLine): a numeric outcome token only, the
// provider's answer must be for that token, at most a week of hourly prices, and a slow provider is cut off.
import test from 'node:test';
import assert from 'node:assert/strict';
import {hoverLine} from '../research/polymarket-history-action.mjs';

const evidenceStore={put:()=> 'ev_0000000000000000'};
const rows=Array.from({length:200},(_,i)=>({time:1_700_000_000+i*3600,price:i/400}));
const tool=(result,calls=[])=>({handler:async args=>{calls.push(args);return typeof result==='function'?result(args):result}});

test('returns the last 168 valid hourly prices for the outcome and asks for one week', async () => {
  const calls=[],result=await hoverLine({evidenceStore,tool:tool({token_id:'123',source:'Polymarket CLOB price history',observed_at:1,rows:[...rows,{time:1.5,price:0.4},{time:1_800_000_000,price:2}]},calls),token_id:'123'});
  assert.deepEqual(calls,[{token_id:'123',interval:'1w'}]);
  assert.equal(result.rows.length,168,'one week of hourly points');
  assert.deepEqual(result.rows.at(-1),rows.at(-1),'invalid times and prices are dropped');
  assert.equal(result.token_id,'123');
});

test('refuses a token that is not a numeric outcome id', async () => {
  await assert.rejects(hoverLine({evidenceStore,tool:tool({}),token_id:'../etc'}),/Invalid outcome token/);
  await assert.rejects(hoverLine({evidenceStore,tool:tool({}),token_id:123}),/Invalid outcome token/);
});

test('refuses a provider answer for another outcome', async () => {
  await assert.rejects(hoverLine({evidenceStore,tool:tool({token_id:'456',rows}),token_id:'123'}),/does not match/);
});

test('gives up on a slow provider at its deadline', async () => {
  const started=Date.now();
  await assert.rejects(hoverLine({evidenceStore,tool:tool(()=>new Promise(()=>{})),token_id:'123',timeoutMs:30}),/timed out/);
  assert.ok(Date.now()-started<1000,'the card is not held past the deadline');
});
