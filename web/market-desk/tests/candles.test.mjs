import assert from 'node:assert/strict';
import { buildCandles, CANDLE_INTERVALS } from '../candles.mjs';

const aapl = '0x' + '1'.repeat(40), msft = '0x' + '2'.repeat(40);
const t0 = 1_800_000_000; // a multiple of 60 and 300
const fill = (id, ts, usd, amount, over = {}) => ({ id, ts, token: aapl, side: 'buy', usd, amount, ...over });

// 1. OHLC follow trade order inside a bucket; volume and counts add up; buckets align to the interval
{
  const { candles, priced_fills, unpriced_fills, first_ts, last_ts } = buildCandles([
    fill('c', t0 + 50, 300, 1.5, { side: 'sell' }), // price 200, last in bucket 0
    fill('a', t0 + 10, 100, 1),                     // price 100, first in bucket 0
    fill('b', t0 + 30, 250, 1),                     // price 250, high
    fill('d', t0 + 70, 90, 1),                      // price 90, bucket 60
  ], { token: aapl, intervalSeconds: 60, since: t0, until: t0 + 120 });
  assert.equal(priced_fills, 4);
  assert.equal(unpriced_fills, 0);
  assert.deepEqual([first_ts, last_ts], [t0 + 10, t0 + 70]);
  assert.deepEqual(candles, [
    { t: t0, open: 100, high: 250, low: 100, close: 200, volume_usd: 650, volume_tokens: 3.5, trades: 3, buys: 2, sells: 1 },
    { t: t0 + 60, open: 90, high: 90, low: 90, close: 90, volume_usd: 90, volume_tokens: 1, trades: 1, buys: 1, sells: 0 },
  ]);
}

// 2. unpriced swaps are counted but never priced; empty intervals have no candle; other tokens and out-of-range fills are ignored
{
  const { candles, priced_fills, unpriced_fills } = buildCandles([
    fill('a', t0 + 5, 100, 1),
    fill('b', t0 + 6, null, 1),              // no USD value
    fill('c', t0 + 7, 50, 0),                // no amount
    fill('d', t0 + 700, 110, 1),             // bucket 600; 300 has nothing
    fill('e', t0 + 8, 999, 1, { token: msft }),
    fill('f', t0 - 1, 999, 1),               // before since
  ], { token: aapl.toUpperCase().replace('0X', '0x'), intervalSeconds: CANDLE_INTERVALS['5m'], since: t0, until: t0 + 900 });
  assert.equal(priced_fills, 2);
  assert.equal(unpriced_fills, 2, 'fills without usd or amount are reported, not priced at zero');
  assert.deepEqual(candles.map(c => [c.t, c.close]), [[t0, 100], [t0 + 600, 110]], 'no carried-forward candle for the empty 5m interval');
}

// 3. equal timestamps order by id, so open and close are deterministic regardless of input order
{
  const rows = [fill('z', t0 + 1, 300, 1), fill('a', t0 + 1, 100, 1)];
  const forward = buildCandles(rows, { token: aapl, intervalSeconds: 60, since: t0, until: t0 + 60 });
  const reverse = buildCandles([...rows].reverse(), { token: aapl, intervalSeconds: 60, since: t0, until: t0 + 60 });
  assert.deepEqual(forward, reverse);
  assert.deepEqual([forward.candles[0].open, forward.candles[0].close], [100, 300]);
}

// 4. the caller's include rule drops untrusted prices and counts them
{
  const { candles, priced_fills, excluded_fills } = buildCandles([fill('a', t0 + 1, 100, 1), fill('b', t0 + 2, 9000, 1, { trusted: false })],
    { token: aapl, intervalSeconds: 60, since: t0, until: t0 + 60, include: f => f.trusted !== false });
  assert.deepEqual([priced_fills, excluded_fills, candles[0].high], [1, 1, 100]);
}

// 5. one pool per series: the busiest by default, a named one, or all mixed
{
  const main = '0x' + 'e'.repeat(40), dust = '0x' + 'f'.repeat(64);
  const rows = [fill('a', t0 + 1, 100, 1, { pool_id: main }), fill('b', t0 + 2, 300, 3, { pool_id: main }), fill('c', t0 + 3, 1, 1000, { pool_id: dust })];
  const busiest = buildCandles(rows, { token: aapl, intervalSeconds: 60, since: t0, until: t0 + 60 });
  assert.equal(busiest.pool_id, main);
  assert.equal(busiest.candles[0].low, 100, 'the abandoned pool does not draw a wick');
  assert.deepEqual(busiest.pools.map(p => [p.pool_id, p.trades, p.volume_usd]), [[main, 2, 400], [dust, 1, 1]]);
  assert.equal(buildCandles(rows, { token: aapl, intervalSeconds: 60, since: t0, until: t0 + 60, pool: dust }).candles[0].close, 0.001);
  const mixed = buildCandles(rows, { token: aapl, intervalSeconds: 60, since: t0, until: t0 + 60, pool: 'all' });
  assert.deepEqual([mixed.pool_id, mixed.candles[0].trades, mixed.candles[0].low], ['all', 3, 0.001]);
}

assert.throws(() => buildCandles([], { token: aapl, intervalSeconds: 0, since: 0, until: 1 }), /positive integer/);
console.log('candles: OHLC order, unpriced swaps excluded, empty intervals absent, deterministic ties passed');
