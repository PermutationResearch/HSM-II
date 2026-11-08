// Hyperliquid candles: the public request it sends, the rows it keeps, and what it says about them. Fetch is the only
// external seam and is faked here.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createHyperliquidCandles, resolveCoin } from '../sources/hyperliquid-candles/hyperliquid-candles.mjs';

const NOW = Date.UTC(2026, 10, 8, 12);
const candle = (t, close, open = close) => ({ t, T: t + 86400000 - 1, s: 'xyz:JPY', i: '1d', o: String(open), c: String(close), h: String(Math.max(open, close) + 0.2), l: String(Math.min(open, close) - 0.2), v: '100', n: 5 });

function reader(body, status = 200) {
  const requests = [];
  const fetchImpl = async (url, init) => { requests.push({ url, body: JSON.parse(init.body) }); return { ok: status === 200, status, json: async () => body }; };
  return { read: createHyperliquidCandles({ fetchImpl, now: () => NOW }), requests };
}

test('common FX and index names resolve to the builder markets; anything else must look like a coin', () => {
  assert.equal(resolveCoin('USD/JPY'), 'xyz:JPY');
  assert.equal(resolveCoin('usdjpy'), 'xyz:JPY');
  assert.equal(resolveCoin('gold'), 'xyz:GOLD');
  assert.equal(resolveCoin('btc'), 'BTC');
  assert.equal(resolveCoin('XYZ:sp500'), 'xyz:SP500');
  assert.throws(() => resolveCoin('drop table'), /Hyperliquid perpetual/);
});

test('a read asks for the right market and window, keeps valid candles in order and marks the open one', async () => {
  const today = Date.UTC(2026, 10, 8), yesterday = today - 86400000;
  const { read, requests } = reader([candle(today, 158.39, 158.15), candle(yesterday, 158.1), { t: 'bad', T: 1, o: 'x' }]);
  const out = await read({ coin: 'USDJPY', interval: '1d', days: 30 });
  assert.equal(requests[0].url, 'https://api.hyperliquid.xyz/info');
  assert.deepEqual(requests[0].body.req, { coin: 'xyz:JPY', interval: '1d', startTime: NOW - 30 * 86400000, endTime: NOW });
  assert.equal(out.coin, 'xyz:JPY');
  assert.deepEqual(out.rows.map(r => r.close), [158.1, 158.39], 'sorted, invalid rows dropped');
  assert.equal(out.rows.at(-1).open_candle, true);
  assert.equal(out.rows[0].open_candle, false);
  assert.match(out.note, /not cash-market quotes/);
  assert.match(out.note, /newest candle is still open/);
});

test('a long range at a short interval is cut to 1000 candles, and the note says so', async () => {
  const { read, requests } = reader([]);
  const out = await read({ coin: 'BTC', interval: '1h', days: 365 });
  assert.equal(requests[0].body.req.startTime, NOW - 1000 * 3600 * 1000);
  assert.match(out.note, /Limited to the latest 1000 candles/);
  await assert.rejects(reader([]).read({ coin: 'BTC', interval: '5m' }), /interval must be one of 1h, 4h, 1d/);
  await assert.rejects(reader({}, 500).read({ coin: 'BTC' }), /HTTP 500/);
});
