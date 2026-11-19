// Thalex reader (2026-11-09): Black-76 holds put-call parity and the textbook ATM value, REST calls are spaced and a
// 429 waits for Retry-After, and the options snapshot merges two feed messages, since one message carries only the
// options that changed (a live probe saw 205 of 216 in one and the 75,000 put missing).
import test from 'node:test';
import assert from 'node:assert/strict';
import { createThalex, black, probAbove, underlyingOf } from '../sources/thalex/thalex.mjs';

test('Black-76 holds put-call parity and the textbook at-the-money value', () => {
  const F = 100, K = 95, T = 0.25, iv = 0.6, c = black('call', F, K, T, iv), p = black('put', F, K, T, iv);
  assert.ok(Math.abs(c.value - p.value - (F - K)) < 1e-9, 'C - P = F - K with zero rates');
  assert.ok(Math.abs(c.delta - p.delta - 1) < 1e-9, 'call delta minus put delta is one');
  assert.ok(Math.abs(black('call', 100, 100, 1, 0.2).value - 7.9656) < 1e-3, 'ATM call is about 0.4 F sigma root T');
  assert.equal(black('put', 100, 110, 0, 0.5).value, 10, 'at expiry the value is intrinsic');
  assert.ok(Math.abs(probAbove(100, 100, 1, 0.2) - 0.4602) < 1e-3, 'probability above the forward is N(-sigma root T / 2)');
  assert.equal(underlyingOf('eth'), 'ETHUSD');
  assert.throws(() => underlyingOf('SOL'), /BTC or ETH/);
});

test('REST calls are spaced, and a 429 waits for Retry-After before retrying', async () => {
  let clock = 0;
  const times = [], waits = [];
  let first = true;
  const fetchImpl = async url => { times.push(clock); if (first && url.includes('ticker')) { first = false; return new Response('', { status: 429, headers: { 'retry-after': '2' } }); } return new Response(JSON.stringify({ result: { ok: url } }), { status: 200 }); };
  const t = createThalex({ fetchImpl, now: () => clock, sleep: async ms => { waits.push(ms); clock += ms; }, gapMs: 260 });
  const [a, b] = await Promise.all([t.index('BTCUSD'), t.ticker('BTC-PERPETUAL')]);
  assert.match(a.ok, /index\?underlying=BTCUSD/);
  assert.match(b.ok, /ticker\?instrument_name=BTC-PERPETUAL/);
  assert.ok(times.every((v, i) => i === 0 || v - times[i - 1] >= 260), `calls at least 260 ms apart: ${times}`);
  assert.ok(waits.includes(2000), `the 429 waited Retry-After: ${waits}`);
  assert.equal(times.length, 3, 'one retry');
});

test('the options snapshot merges two feed messages before answering', async () => {
  class FakeSocket {
    constructor() { setTimeout(() => this.onopen(), 0); }
    send(text) { const { params } = JSON.parse(text); const ch = params.channels[0]; const row = (iv) => [1, 10, 100, 101, iv, [9, 1], [11, 1], null];
      setTimeout(() => this.onmessage({ data: JSON.stringify({ id: 1, result: [ch] }) }), 1);
      setTimeout(() => this.onmessage({ data: JSON.stringify({ channel_name: ch, notification: { tickers: { 'BTC-A-C': row(0.5) } } }) }), 2);
      setTimeout(() => this.onmessage({ data: JSON.stringify({ channel_name: ch, notification: { tickers: { 'BTC-B-P': row(0.6) } } }) }), 3); }
    close() {}
  }
  const snap = await createThalex({ WebSocketImpl: FakeSocket }).optionsSnapshot('BTCUSD');
  assert.deepEqual(Object.keys(snap).sort(), ['BTC-A-C', 'BTC-B-P'], 'both messages are in the snapshot');
  assert.deepEqual(snap['BTC-B-P'], { at: 1, mark: 10, index: 100, forward: 101, iv: 0.6, bid: 9, ask: 11 });
});

test('skew history: Thalex\'s published file is read by delta, stamped at each bar\'s close, and refused when its shape changes', async () => {
  const asked = [], files = { 'manifest.json': { schema: 'thalex-skew-history', version: 3, asset: 'BTC', sourceThrough: { marks: 1794117600 }, prepared: { 25: 'btc-25.json' } }, 'btc-25.json': { version: 1, rows: [[1794117600, 30, 0.375, 0.416, 0, 0, 0.4], [1794031200, 30, 0.36, 0.4], [1794117600, 90, 0.4, 0.43], 'junk', [1, 30, null, 0.4]] } };
  const fetchImpl = async url => { asked.push(url); const name = url.split('/').at(-1); return files[name] ? new Response(JSON.stringify(files[name])) : new Response('{}', { status: 404 }); };
  const thalex = createThalex({ fetchImpl }), got = await thalex.skewHistory({ underlying: 'btc', delta: 25 });
  assert.deepEqual(asked, ['https://thalextech.github.io/skew/history-cache/btc/manifest.json', 'https://thalextech.github.io/skew/history-cache/btc/btc-25.json']);
  assert.deepEqual(got.rows, [{ time: 1794031200 + 3600, tenor_days: 30, call_iv: 0.36, put_iv: 0.4 }, { time: 1794117600 + 3600, tenor_days: 30, call_iv: 0.375, put_iv: 0.416 }, { time: 1794117600 + 3600, tenor_days: 90, call_iv: 0.4, put_iv: 0.43 }], 'oldest first; rows that are not four numbers are left out');
  assert.deepEqual([got.underlying, got.delta, got.source_through], ['BTC', 25, 1794117600]);
  await assert.rejects(thalex.skewHistory({ delta: 10 }), /delta must be 15, 25 or 35/);
  await assert.rejects(thalex.skewHistory({ underlying: 'SOL' }), /underlying must be BTC or ETH/);
  await assert.rejects(thalex.skewHistory({ delta: 15 }), /shape this reader does not know/, 'a delta the manifest does not list');
  await assert.rejects(createThalex({ fetchImpl: async () => new Response('{}', { status: 503 }) }).skewHistory({}), /history cache returned HTTP 503/);
});
