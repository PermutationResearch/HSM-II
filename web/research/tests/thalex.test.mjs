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
  // Read 90 minutes after the file's last bar, so no hour after it has closed yet and nothing is rebuilt.
  const thalex = createThalex({ fetchImpl, now: () => (1794117600 + 1.5 * 3600) * 1000 }), got = await thalex.skewHistory({ underlying: 'btc', delta: 25 });
  assert.deepEqual(asked, ['https://thalextech.github.io/skew/history-cache/btc/manifest.json', 'https://thalextech.github.io/skew/history-cache/btc/btc-25.json']);
  assert.deepEqual(got.rows, [{ time: 1794031200 + 3600, tenor_days: 30, call_iv: 0.36, put_iv: 0.4 }, { time: 1794117600 + 3600, tenor_days: 30, call_iv: 0.375, put_iv: 0.416 }, { time: 1794117600 + 3600, tenor_days: 90, call_iv: 0.4, put_iv: 0.43 }], 'oldest first; rows that are not four numbers are left out');
  assert.deepEqual([got.underlying, got.delta, got.source_through, got.rebuilt_from, got.rebuilt_through], ['BTC', 25, 1794117600, null, null]);
  await assert.rejects(thalex.skewHistory({ delta: 10 }), /delta must be 15, 25 or 35/);
  await assert.rejects(thalex.skewHistory({ underlying: 'SOL' }), /underlying must be BTC or ETH/);
  await assert.rejects(thalex.skewHistory({ delta: 15 }), /shape this reader does not know/, 'a delta the manifest does not list');
  await assert.rejects(createThalex({ fetchImpl: async () => new Response('{}', { status: 503 }) }).skewHistory({}), /history cache returned HTTP 503/);
});

// A fake Thalex for the rebuild: the published file, the instruments list and hourly index and mark histories. Each test
// passes its own `api`, because fetched hours are remembered per API base for the process (the desk makes a reader per read).
const H = 3600, D = 86400, DAY0 = Date.UTC(2026, 10, 21) / 1000, NOW_MS = (DAY0 + 6.5 * H) * 1000;   // 2026-11-21 06:30 UTC
function fakeThalex({ api, through = DAY0 - 3 * D + 6 * H, published = [[DAY0 - 3 * D + 6 * H, 30, 0.41, 0.47]], expiries = [[20, 0], [45, 0], [70, 0], [120, 0]], strikes = Array.from({ length: 25 }, (_, i) => 40000 + i * 2500), iv = () => 0.5, index = 60000 }) {
  const calls = [], instruments = [];
  for (const [days, listed] of expiries) for (const k of strikes) for (const type of ['call', 'put']) instruments.push({ instrument_name: `BTC-${days}D-${k}-${type[0].toUpperCase()}`, type: 'option', underlying: 'BTCUSD', option_type: type, strike_price: k, expiration_timestamp: DAY0 + days * D + 8 * H, create_time: listed });
  const bars = (from, to, row) => { const out = []; for (let h = Math.ceil(from / H) * H; h < to && h <= DAY0 + 5 * H; h += H) { const r = row(h); if (r) out.push(r); } return out; };
  const fetchImpl = async url => {
    const u = new URL(url), name = u.pathname.split('/').at(-1), q = Object.fromEntries(u.searchParams), from = Number(q.from), to = Number(q.to);
    calls.push(name);
    const json = body => new Response(JSON.stringify(body));
    if (name === 'manifest.json') return json({ schema: 'thalex-skew-history', version: 3, sourceThrough: { marks: through }, prepared: { 25: 'btc-25.json' } });
    if (name === 'btc-25.json') return json({ version: 1, rows: published });
    if (name === 'instruments') return json({ result: instruments });
    if (name === 'index_price_historical_data') return json({ result: { index: bars(from, to, h => [h, index, index, index, index]) } });
    if (name === 'mark_price_historical_data') {
      const o = instruments.find(i => i.instrument_name === q.instrument_name);
      return json({ result: { mark: bars(from, to, h => (o.create_time <= h ? [h, 1, 1, 1, 1, 0, 0, 0, iv(o, h), null] : null)) } });
    }
    return new Response('{}', { status: 404 });
  };
  return { calls, read: () => createThalex({ fetchImpl, now: () => NOW_MS, sleep: async () => {}, gapMs: 0, api }).skewHistory({ delta: 25 }) };
}
const close = (a, b, eps = 1e-6) => Math.abs(a - b) < eps;

test('skew history: the days after the published file are rebuilt from hourly marks, one reading a day, and marked', async () => {
  const fake = fakeThalex({ api: 'https://thalex.test/rebuild-flat' }), got = await fake.read();
  const rebuilt = got.rows.filter(r => r.rebuilt);
  assert.deepEqual([...new Set(rebuilt.map(r => r.time))], [DAY0 - 2 * D, DAY0 - D, DAY0, DAY0 + 6 * H], 'the 23:00 bar of 18, 19 and 20 November (closing at midnight), then today\'s latest full hour');
  assert.deepEqual(rebuilt.map(r => r.tenor_days), [30, 90, 30, 90, 30, 90, 30, 90]);
  assert.ok(rebuilt.every(r => r.time > got.source_through + H && r.rebuilt === true), 'only after the published file');
  assert.deepEqual([got.rebuilt_from, got.rebuilt_through], [DAY0 - 2 * D, DAY0 + 6 * H]);
  assert.match(got.source, /later days rebuilt from Thalex public option marks/);
  assert.deepEqual(got.rows[0], { time: DAY0 - 3 * D + 7 * H, tenor_days: 30, call_iv: 0.41, put_iv: 0.47 }, 'the published row stays first and unmarked');
  assert.ok(rebuilt.every(r => close(r.call_iv, 0.5) && close(r.put_iv, 0.5)), 'a flat smile gives call IV = put IV, so skew 0');
  const marks = fake.calls.filter(c => c === 'mark_price_historical_data').length;
  assert.ok(marks > 0 && marks < 40, `${marks} mark histories for 4 expiries x 25 strikes x 2 types: only the band around the delta`);
  const again = await fake.read();
  assert.deepEqual(again.rows, got.rows, 'a new reader on the same API gives the same rows');
  assert.equal(fake.calls.filter(c => c === 'mark_price_historical_data').length, marks, 'from the remembered hours, with no new mark calls');
});

test('skew history: higher put IV gives negative call minus put, and a published row wins where both exist', async () => {
  // The file says it runs to 18 Nov 06:00 but holds a row for that day's 23:00 bar: that row is kept and the day is not rebuilt.
  const late = DAY0 - 3 * D + 23 * H, fake = fakeThalex({ api: 'https://thalex.test/rebuild-skewed', published: [[DAY0 - 3 * D + 6 * H, 30, 0.41, 0.47], [late, 30, 0.42, 0.48], [late, 90, 0.43, 0.49]], iv: o => (o.option_type === 'put' ? 0.6 : 0.5) });
  const got = await fake.read(), rebuilt = got.rows.filter(r => r.rebuilt);
  assert.deepEqual(got.rows.filter(r => r.time === late + H), [{ time: late + H, tenor_days: 30, call_iv: 0.42, put_iv: 0.48 }, { time: late + H, tenor_days: 90, call_iv: 0.43, put_iv: 0.49 }], 'the published reading, not a rebuilt one');
  assert.equal(got.rebuilt_from, DAY0 - D, 'rebuilding starts after the last published bar');
  assert.ok(rebuilt.length && rebuilt.every(r => close(r.call_iv, 0.5) && close(r.put_iv, 0.6) && r.call_iv - r.put_iv < 0), 'puts priced richer: skew negative, 10 vol points');
});

test('skew history: a day without expiries on either side of a tenor, or strikes on either side of the delta, is left out', async () => {
  // The 20- and 45-day expiries list on 20 Nov: before that only the 70- and 120-day ones exist, too far for 30 days (15 to 60 alone).
  const fake = fakeThalex({ api: 'https://thalex.test/rebuild-listing', expiries: [[20, DAY0 - D], [45, DAY0 - D], [70, 0], [120, 0]] }), got = await fake.read(), rebuilt = got.rows.filter(r => r.rebuilt);
  assert.deepEqual(rebuilt.filter(r => r.tenor_days === 30).map(r => r.time), [DAY0, DAY0 + 6 * H], 'no 30-day reading before the near expiries listed');
  assert.deepEqual(rebuilt.filter(r => r.tenor_days === 90).map(r => r.time), [DAY0 - 2 * D, DAY0 - D, DAY0, DAY0 + 6 * H], 'the 90-day tenor had its expiries all along');
  // Strikes only within 4% of the index: the 25-delta call and put lie beyond them, and nothing is read past the outer strikes.
  const narrow = fakeThalex({ api: 'https://thalex.test/rebuild-narrow', strikes: [58000, 59000, 60000, 61000, 62000] }), none = await narrow.read();
  assert.deepEqual([none.rows.filter(r => r.rebuilt).length, none.rebuilt_from, none.rebuilt_through], [0, null, null], 'no extrapolation beyond the outermost strikes');
  assert.equal(none.rows.length, 1, 'the published rows still come back');
});

test('skew history: a failed rebuild keeps the published rows and says why', async () => {
  const files = { 'manifest.json': { schema: 'thalex-skew-history', version: 3, sourceThrough: { marks: DAY0 - 3 * D }, prepared: { 25: 'btc-25.json' } }, 'btc-25.json': { version: 1, rows: [[DAY0 - 3 * D, 30, 0.4, 0.45]] } };
  const got = await createThalex({ fetchImpl: async url => (files[url.split('/').at(-1)] ? new Response(JSON.stringify(files[url.split('/').at(-1)])) : new Response('{}', { status: 503 })), now: () => NOW_MS, sleep: async () => {}, gapMs: 0, api: 'https://thalex.test/rebuild-down' }).skewHistory({ delta: 25 });
  assert.deepEqual([got.rows.length, got.rebuilt_from, got.rebuild_error], [1, null, 'Thalex returned HTTP 503']);
});
