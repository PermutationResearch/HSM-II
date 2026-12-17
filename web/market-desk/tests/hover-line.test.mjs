// The hover card's price line (research/polymarket-history-action.mjs hoverLine): a numeric outcome token only, the
// provider's answer must be for that token, at most a week of hourly prices, and a slow provider is cut off.
import test from 'node:test';
import assert from 'node:assert/strict';
import {hoverLine,kalshiHoverLine} from '../research/polymarket-history-action.mjs';

const rows=Array.from({length:200},(_,i)=>({time:1_700_000_000+i*3600,price:i/400}));
const tool=(result,calls=[])=>({handler:async args=>{calls.push(args);return typeof result==='function'?result(args):result}});

test('returns the last 168 valid hourly prices for the outcome and asks for one week', async () => {
  const calls=[],result=await hoverLine({tool:tool({token_id:'123',source:'Polymarket CLOB price history',observed_at:1,rows:[...rows,{time:1.5,price:0.4},{time:1_800_000_000,price:2}]},calls),token_id:'123'});
  assert.deepEqual(calls,[{token_id:'123',interval:'1w'}]);
  assert.equal(result.rows.length,168,'one week of hourly points');
  assert.deepEqual(result.rows.at(-1),rows.at(-1),'invalid times and prices are dropped');
  assert.equal(result.token_id,'123');
});

test('refuses a token that is not a numeric outcome id', async () => {
  await assert.rejects(hoverLine({tool:tool({}),token_id:'../etc'}),/Invalid outcome token/);
  await assert.rejects(hoverLine({tool:tool({}),token_id:123}),/Invalid outcome token/);
});

test('refuses a provider answer for another outcome', async () => {
  await assert.rejects(hoverLine({tool:tool({token_id:'456',rows}),token_id:'123'}),/does not match/);
});

test('gives up on a slow provider at its deadline', async () => {
  const started=Date.now();
  await assert.rejects(hoverLine({tool:tool(()=>new Promise(()=>{})),token_id:'123',timeoutMs:30}),/timed out/);
  assert.ok(Date.now()-started<1000,'the card is not held past the deadline');
});

// A Kalshi market's line (2026-11-09): by ticker, hourly for a week, the provider's answer must be for that market.
test('a Kalshi line asks for a week of hourly closes for the upper-cased ticker', async () => {
  const calls=[],result=await kalshiHoverLine({tool:tool(args=>({ticker:args.ticker,source:'Kalshi public candlesticks',observed_at:1,rows:[...rows,{time:1_800_000_000,price:-1}]}),calls),ticker:' kxsb-27-gb '});
  assert.deepEqual(calls,[{ticker:'KXSB-27-GB',interval:'1h',days:7}]);
  assert.equal(result.ticker,'KXSB-27-GB');assert.equal(result.rows.length,168,'one week of hourly points');
  assert.deepEqual(result.rows.at(-1),rows.at(-1),'invalid prices are dropped');
});

test('a Kalshi line refuses a malformed ticker and another market\'s answer, and gives up at its deadline', async () => {
  await assert.rejects(kalshiHoverLine({tool:tool({}),ticker:'../etc'}),/Invalid Kalshi ticker/);
  await assert.rejects(kalshiHoverLine({tool:tool({}),ticker:7}),/Invalid Kalshi ticker/);
  await assert.rejects(kalshiHoverLine({tool:tool({ticker:'KXOTHER',rows}),ticker:'KXSB-27-GB'}),/does not match/);
  await assert.rejects(kalshiHoverLine({tool:tool(()=>new Promise(()=>{})),ticker:'KXSB-27-GB',timeoutMs:30}),/timed out/);
});

// A market opened today has one hourly close at most (2026-11-09): its line is the last day by the minute instead.
const TODAY='KXBTCD-26NOV1017-T72999.99',minutes=Array.from({length:600},(_,i)=>({time:1_700_000_000+i*60,price:0.3+i/3000}));
test('a Kalshi market with fewer than two hourly closes gets its last day by the minute, thinned to 168 points', async () => {
  const calls=[],result=await kalshiHoverLine({tool:tool(args=>({ticker:args.ticker,source:'Kalshi public candlesticks',observed_at:1,rows:args.interval==='1h'?[rows[0]]:minutes}),calls),ticker:TODAY});
  assert.deepEqual(calls,[{ticker:TODAY,interval:'1h',days:7},{ticker:TODAY,interval:'1m',days:1}],'hourly first, then one day of minutes');
  assert.equal(result.rows.length,168,'no more points than the week line carries');
  assert.deepEqual([result.rows[0],result.rows.at(-1)],[minutes[0],minutes.at(-1)],'the first and the latest minute are kept');
  assert.equal(result.interval,'1d','the answer says it covers a day');
});

test('both Kalshi reads share one deadline', async () => {
  const started=Date.now();
  await assert.rejects(kalshiHoverLine({tool:tool(args=>args.interval==='1h'?{ticker:args.ticker,rows:[]}:new Promise(()=>{})),ticker:TODAY,timeoutMs:30}),/timed out/);
  assert.ok(Date.now()-started<1000,'the card is not held past the deadline');
});
