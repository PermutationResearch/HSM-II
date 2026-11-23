// Deribit options views (2026-11-09, what greeks.live shows) on a deterministic tape (deribit-fixture.mjs): max pain
// and put/call open interest worked by hand, a block's legs kept together across a page boundary and named from its
// combo code, large single trades split from blocks, DVOL rank and percentile, and Deribit as the default venue when
// the desk has its reader.
import test from 'node:test';
import assert from 'node:assert/strict';
import { thalexTools, maxPain, comboName } from '../research/thalex-options.mjs';
import { market, NOW } from './thalex-fixture.mjs';
import { deribitMarket, EXPIRY_A, FORWARD_A, CODE_A } from './deribit-fixture.mjs';

const tools = (opts) => Object.fromEntries(thalexTools(market(), { now: () => NOW, deribit: deribitMarket(opts) }).map(t => [t.name, t.handler]));

test('max pain is the strike that pays holders the least; put/call open interest sums each side', async () => {
  const r = await tools().options_open_interest({ expiry: EXPIRY_A });
  assert.equal(r.exchange, 'deribit');
  assert.equal(r.mode, 'expiry');
  assert.equal(r.max_pain, 100000, 'worked by hand in the fixture');
  assert.equal(r.max_pain_payout_usd, 50000);
  assert.equal(r.call_oi, 200);
  assert.equal(r.put_oi, 170);
  assert.equal(r.put_call_oi, 0.85);
  assert.equal(r.put_call_volume, 0.5, 'puts traded 4 a strike, calls 8');
  assert.deepEqual(r.rows.map(x => x.strike), [90000, 95000, 100000, 105000, 110000], 'strikes with open interest, in order');
  assert.equal(r.forward, FORWARD_A);
  assert.equal(r.notional_usd, 370 * 100000);
});

test('without an expiry the open interest is listed per expiry, each with its max pain', async () => {
  const r = await tools().options_open_interest({});
  assert.equal(r.mode, 'all');
  assert.deepEqual(r.expiries, r.rows.map(row => row.expiry), 'expiry selector lists the live board dates');
  assert.deepEqual(r.rows.map(x => [x.expiry, x.call_oi, x.put_oi, x.max_pain]), [[EXPIRY_A, 200, 170, 100000], [r.rows[1].expiry, 20, 10, 100000]]);
  assert.equal(r.put_call_oi, round(180 / 220));
});

test('maxPain on its own: a lone call pays nothing at or below its strike', () => {
  assert.deepEqual(maxPain([{ strike: 100, type: 'call', open_interest: 5 }, { strike: 120, type: 'call', open_interest: 1 }]), { strike: 100, payout: 0 });
});

test('a block whose legs straddle a page boundary keeps both legs; premium is signed from the buyer', async () => {
  const r = await tools({ pageSize: 3 }).options_block_trades({ hours: 24 });
  assert.equal(r.complete, true);
  assert.equal(r.block_count, 1);
  const b = r.blocks[0];
  assert.equal(b.strategy, 'put spread', 'named from the combo code');
  assert.deepEqual(b.legs.map(l => [l.direction, l.strike, l.type, l.expiry_code]), [['buy', 95000, 'put', CODE_A], ['sell', 90000, 'put', CODE_A]]);
  assert.equal(b.premium_usd, 12000, 'bought 10 at 0.02 BTC, sold 10 at 0.008 BTC, index 100k');
  assert.equal(b.notional_usd, 2000000);
  assert.deepEqual(r.strategies, [{ name: 'put spread', count: 1 }]);
});

test('large single trades are listed apart from blocks; small ones are left out', async () => {
  const r = await tools().options_block_trades({ hours: 24 });
  assert.deepEqual(r.large_trades.map(l => [l.instrument, l.notional_usd, l.premium_usd]), [[r.large_trades[0].instrument, 500000, 15000]]);
  assert.match(r.large_trades[0].instrument, /-100000-C$/);
  const raised = await tools().options_block_trades({ hours: 24, large_trade_usd: 600000 });
  assert.equal(raised.large_trades.length, 0);
});

test('comboName reads the strategy code; an unknown code is shown as is', () => {
  assert.equal(comboName('BTC-PSR12-27NOV26-75000_70000'), 'put ratio 1x2');
  assert.equal(comboName('ETH-ZZZ-27NOV26'), 'ZZZ');
  assert.equal(comboName(null), null);
});

test('DVOL rank places today between the window low and high; percentile counts lower closes', async () => {
  const r = await tools().dvol_history({ days: 30 });
  assert.equal(r.latest, 45);
  assert.equal(r.low, 30);
  assert.equal(r.high, 60);
  assert.equal(r.iv_rank_pct, 50);
  assert.equal(r.iv_percentile_pct, 40);
  assert.equal(r.rows.length, 5);
});

test('the options views read Deribit by default when the desk has its reader, and Thalex when asked', async () => {
  const t = tools();
  const d = await t.option_chain({ expiry: EXPIRY_A });
  assert.equal(d.exchange, 'deribit');
  assert.equal(d.forward, FORWARD_A);
  const x = await t.vol_term_structure({ exchange: 'thalex' });
  assert.equal(x.exchange, 'thalex');
  const plain = Object.fromEntries(thalexTools(market(), { now: () => NOW }).map(v => [v.name, v.handler]));
  assert.equal((await plain.vol_skew({})).exchange, 'thalex', 'no Deribit reader: Thalex');
});

// The mark alone cannot say whether a leg is executable or how deep it is (2026-11-11): the payoff carries the venue's
// bid, ask, open interest and volume, and names the mark as a mark.
test('a payoff leg carries its quote and open interest, and the mark is named as such', async () => {
  const r = await tools().options_payoff({ legs: [{ type: 'call', strike: 100000, expiry: EXPIRY_A }] });
  assert.equal(r.quote_kind, 'mark');
  assert.deepEqual([r.legs[0].bid, r.legs[0].ask, r.legs[0].open_interest, r.legs[0].volume], [980, 1020, 50, 8]);
});

function round(v) { return Math.round(v * 1e4) / 1e4; }

// Owner, 2026-11-12: a Deribit term structure's realized vol is computed on the Thalex index (the Deribit reader has no
// index history), which only the note said. The result names it beside the figures.
test('a term structure names the index its realized vol is computed on', async () => {
  const d = await tools().vol_term_structure({});
  assert.equal(d.exchange, 'deribit');
  assert.match(d.realized_vol_source ?? '', /^Thalex BTCUSD index/);
});
