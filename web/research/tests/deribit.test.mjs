// Deribit reader (2026-11-09): inverse options are quoted in the coin, so marks convert to USD at the index and IV
// arrives in percent; a leg of a block that falls past a page boundary is still read; only BTC and ETH are listed.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createDeribit, currencyOf } from '../sources/deribit/deribit.mjs';

const NOW = 1_800_000_000_000;
const reply = result => new Response(JSON.stringify({ result }), { status: 200 });

test('marks convert from the coin to USD at the index; IV becomes a fraction; the forward is kept', async () => {
  const fetchImpl = async url => {
    const m = new URL(url).pathname.split('/').pop();
    if (m === 'get_instruments') return reply([{ instrument_name: 'BTC-19JAN27-100000-C', option_type: 'call', strike: 100000, expiration_timestamp: NOW + 4 * 86400000 }]);
    return reply([{ instrument_name: 'BTC-19JAN27-100000-C', mark_price: 0.025, mark_iv: 48.5, underlying_price: 100200, estimated_delivery_price: 99800, open_interest: 12, volume: 3, bid_price: 0.024, ask_price: null }]);
  };
  const [o] = await createDeribit({ fetchImpl, now: () => NOW, gapMs: 0 }).options('btc');
  assert.equal(o.mark, 0.025 * 99800);
  assert.equal(o.bid, 0.024 * 99800);
  assert.equal(o.ask, null, 'no ask stays empty, never zero');
  assert.equal(o.iv, 0.485);
  assert.equal(o.forward, 100200);
  assert.equal(o.expiry_date, new Date(NOW + 4 * 86400000).toISOString().slice(0, 10));
});

test('a page that ends inside one millisecond is read again from that millisecond, without duplicates', async () => {
  const tape = [{ trade_id: 'a', timestamp: NOW - 10 }, { trade_id: 'b', timestamp: NOW - 20 }, { trade_id: 'c', timestamp: NOW - 20 }, { trade_id: 'd', timestamp: NOW - 30 }];
  const fetchImpl = async url => { const q = new URL(url).searchParams, within = tape.filter(t => t.timestamp <= Number(q.get('end_timestamp'))); return reply({ trades: within.slice(0, 2), has_more: within.length > 2 }); };
  const r = await createDeribit({ fetchImpl, now: () => NOW, gapMs: 0 }).trades('BTC', { hours: 1 });
  assert.deepEqual(r.trades.map(t => t.trade_id), ['a', 'b', 'c', 'd']);
  assert.equal(r.complete, true);
});

test('only BTC and ETH options are listed', () => {
  assert.equal(currencyOf('ethusd'), 'ETH');
  assert.throws(() => currencyOf('SOL'), /BTC or ETH/);
});

test('daily closes: a bar keeps its 08:00 UTC opening time, one that has not closed is left out, and an unknown future gives no rows', async () => {
  // NOW is 08:00 UTC, the moment a Deribit daily bar closes: the bar that opened 24 hours ago has just closed, the one opening now has not.
  const day = Math.floor(NOW / 1000), asked = [];
  const fetchImpl = async url => { const u = new URL(url); asked.push(Object.fromEntries(u.searchParams));
    if (u.searchParams.get('instrument_name') === 'BTC-27DEC30') return new Response(JSON.stringify({ error: { message: 'instrument not found' } }), { status: 400 });
    return reply({ status: 'ok', ticks: [(day - 2 * 86400) * 1000, (day - 86400) * 1000, day * 1000], close: [100, 0, 105] }); };
  const deribit = createDeribit({ fetchImpl, now: () => NOW, gapMs: 0 });
  const perp = await deribit.dailyCloses({ instrument: 'BTC-PERPETUAL', days: 30 });
  assert.equal(new Date(NOW).getUTCHours(), 8);
  assert.deepEqual(perp.rows, [{ time: day - 2 * 86400, close: 100 }], 'a zero close is dropped and so is the bar that has only just opened');
  assert.deepEqual([asked[0].resolution, Number(asked[0].end_timestamp) - Number(asked[0].start_timestamp)], ['1D', 30 * 86_400_000]);
  assert.deepEqual((await deribit.dailyCloses({ instrument: 'BTC-27DEC30', from: day - 86400 * 10, to: day })).rows, []);
  await assert.rejects(deribit.dailyCloses({ instrument: 'BTC-100000-C', days: 5 }), /perpetual or dated future/);
  await assert.rejects(deribit.dailyCloses({ instrument: 'BTC-PERPETUAL' }), /from and to are times in seconds/);
});

// Option trades for the skew rebuild. A trade on `day` at hour `h`, with the index at 100.
const DAY0 = Date.UTC(2026, 9, 28) / 1000, trade = (name, iv, h = 23, index = 100) => ({ instrument_name: name, iv, index_price: index, timestamp: (DAY0 + h * 3600) * 1000, amount: 1 });
const near = (a, b, eps = 1e-3) => assert.ok(Math.abs(a - b) <= eps, `${a} is not ${b}`);

test('a trade is placed on its smile by the Black-76 delta its own volatility gives', async () => {
  const { tradePoint } = await import('../sources/deribit/deribit.mjs');
  // At the money, 50% volatility, expiry 08:00 UTC on 27 Nov 2026: d1 is half of sigma root T.
  const call = tradePoint(trade('BTC-27NOV26-100-C', 50, 8)), t = 30 / 365.25, d1 = 0.5 * Math.sqrt(t) / 2;
  assert.deepEqual([call.expiry, call.strike, call.type], [Date.UTC(2026, 10, 27, 8) / 1000, 100, 'C']);
  near(call.delta, 0.52856, 1e-4);                                  // N(0.07165), from the normal table
  near(tradePoint(trade('BTC-27NOV26-100-P', 50, 8)).delta, call.delta - 1, 1e-9);
  assert.ok(Math.abs(d1 - 0.07165) < 1e-4);
  for (const bad of [trade('BTC-PERPETUAL', 50), trade('BTC-27NOV26-100-C', 0), trade('BTC-27OCT26-100-C', 50), { ...trade('BTC-27NOV26-100-C', 50), index_price: null }, trade('BTC-27XXX26-100-C', 50)]) assert.equal(tradePoint(bad), null);
});

test('skew is read between traded contracts and between expiries, and a delta with nothing around it is left out', async () => {
  const { tradePoint, skewFromTrades } = await import('../sources/deribit/deribit.mjs'), at = DAY0 + 86400;
  // One expiry at 30 days. Calls at two strikes either side of 25 delta, puts likewise; the 5-delta wings never traded.
  const calls = [trade('BTC-28NOV26-108-C', 52), trade('BTC-28NOV26-116-C', 60)], puts = [trade('BTC-28NOV26-93-P', 58), trade('BTC-28NOV26-86-P', 70)], x = t => Math.abs(tradePoint(t).delta) * 100, between = (a, b, d) => a.iv + (b.iv - a.iv) * (d - x(a)) / (x(b) - x(a));
  assert.ok(x(calls[1]) < 25 && x(calls[0]) > 25 && x(puts[1]) < 25 && x(puts[0]) > 25, 'the fixture straddles 25 delta on both sides');
  const stale = trade('BTC-28NOV26-108-C', 99, 2), later = { ...trade('BTC-28NOV26-108-C', 99), timestamp: (at + 60) * 1000 };
  const one = skewFromTrades([stale, ...calls, ...puts, later], { at });
  near(one[25].call_iv, between(calls[0], calls[1], 25)); near(one[25].put_iv, between(puts[0], puts[1], 25)); near(one[25].skew, one[25].call_iv - one[25].put_iv);
  assert.ok(one[25].skew < 0, 'puts richer than calls reads as a negative skew');
  assert.deepEqual(Object.keys(one).map(Number).filter(d => d < 15), [], 'no trade beyond the 5 and 10 delta points, so they are not guessed');
  // Two expiries, 20 and 40 days out, each flat at 40 and 60 vol: 30 days is read in total variance, not as the average.
  const flat = (date, iv) => [['96-C', iv], ['125-C', iv], ['104-P', iv], ['78-P', iv]].map(([k, v]) => trade(`BTC-${date}-${k}`, v));
  const two = skewFromTrades([...flat('18NOV26', 40), ...flat('8DEC26', 60)], { at });
  const d20 = (Date.UTC(2026, 10, 18, 8) / 1000 - at) / 86400, d40 = (Date.UTC(2026, 11, 8, 8) / 1000 - at) / 86400, want = Math.sqrt((1600 * d20 + (3600 * d40 - 1600 * d20) * (30 - d20) / (d40 - d20)) / 30);
  near(two[25].call_iv, want); near(two[25].put_iv, want); near(two[25].skew, 0);
  assert.ok(want > 50.5 && want < 54.5, `total variance gives ${want}, above the plain average of 50`);
  assert.deepEqual(skewFromTrades(flat('30OCT26', 40), { at }), {}, 'an expiry under two days away is not used');
  assert.deepEqual(skewFromTrades(flat('26MAR27', 40), { at }), {}, 'nor is one more than twice the tenor away, alone');
});

test('the skew reader takes each day\'s closing trades once, pages only a short first page, and refuses a long read unless asked to wait', async () => {
  const day = DAY0, asked = [], rows = (h, from = day) => [['96-C', 40], ['125-C', 44], ['104-P', 48], ['78-P', 60]].map(([k, v]) => ({ ...trade(`BTC-27NOV26-${k}`, v, h), timestamp: (from + h * 3600) * 1000 }));
  const fetchImpl = async url => { const u = new URL(url), from = Number(u.searchParams.get('start_timestamp')) / 1000, end = Number(u.searchParams.get('end_timestamp')); asked.push([u.host.split('.')[0], from, end]);
    if (u.host.startsWith('history') && from === day - 86400) return reply({ trades: [], has_more: false });                                  // nothing in the history host for that day
    if (from === day && end === (day + 86400) * 1000 - 1) return reply({ trades: rows(23.5), has_more: true });                               // a first page spanning half an hour
    return reply({ trades: rows(21, from), has_more: false }); };
  const deribit = createDeribit({ fetchImpl, now: () => (day + 86400 + 3600) * 1000, gapMs: 0 });
  const got = await deribit.optionSkew({ days: 2 });
  assert.deepEqual(asked.map(a => a[0]), ['history', 'www', 'history', 'history'], 'the live host is asked only when the history host has nothing; a second page follows a short first one');
  assert.equal(asked[3][2], (day + 23.5 * 3600) * 1000 - 1, 'the second page ends just before the oldest trade of the first');
  assert.deepEqual(got.rows.map(r => [r.time, r.trades, Object.keys(r.skew).length > 0]), [[day - 86400, 4, true], [day, 8, true]]);
  await deribit.optionSkew({ days: 2 });
  assert.equal(asked.length, 4, 'a day already worked out is not read again');
  await assert.rejects(deribit.optionSkew({ days: 60, limit: 45 }), /rebuilding 58 days of skew takes about one request a day; at most 45/);
  assert.equal(asked.length, 4, 'a refused read makes no request');
});
