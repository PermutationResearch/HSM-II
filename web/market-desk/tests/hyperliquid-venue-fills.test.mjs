import assert from 'node:assert/strict';
import { createVenueFills, describeVenueFill, VENUE } from '../hyperliquid-venue-fills.mjs';

const addr = n => '0x' + String(n).padStart(40, '0');
const row = (tid, over = {}) => ({ tid: String(tid), ts_ms: 1_000_000 + Number(tid) * 1000, coin: 'BTC', side: 'buy', usd: 20_000, addr: addr(1), anchor_state: 'anchoring', ts_future: false, ...over });
const venueFill = (tid, dir, startPosition, sz = '0.5', closedPnl = '0.0') => ({ tid: Number(tid), dir, startPosition, sz, closedPnl, coin: 'BTC' });

function fakeVenue(byUser) {
  const calls = [];
  const fetchImpl = async (url, init) => {
    const body = JSON.parse(init.body); calls.push({ url, ...body });
    const reply = byUser[body.user];
    if (typeof reply === 'number') return { ok: false, status: reply, json: async () => ({}) };
    return { ok: true, status: 200, json: async () => reply ?? [] };
  };
  return { calls, fetchImpl };
}

// 1. every venue direction becomes a bias and a readable effect; unknown directions keep their own name
{
  const d = (dir, start, sz = 0.5, pnl = 0) => describeVenueFill({ dir, start_position: start, sz, closed_pnl: pnl }, 'BTC');
  assert.deepEqual(d('Open Long', 0), { bias: 'bullish', effect: 'Opened long 0.5 BTC' });
  assert.deepEqual(d('Open Long', 0.25), { bias: 'bullish', effect: 'Added to long → 0.75 BTC' });
  assert.deepEqual(d('Open Short', -1), { bias: 'bearish', effect: 'Added to short → 1.5 BTC' });
  assert.deepEqual(d('Close Long', 2, 0.5, -75.9), { bias: 'long-exit', effect: 'Cut long → 1.5 BTC · PnL −$76' });
  assert.deepEqual(d('Close Long', 0.5, 0.5, 12), { bias: 'long-exit', effect: 'Closed long · PnL +$12' });
  assert.deepEqual(d('Close Short', -0.5), { bias: 'short-exit', effect: 'Closed short' });
  assert.deepEqual(d('Long > Short', 0.2, 0.5), { bias: 'bearish', effect: 'Flipped long → short 0.3 BTC' });
  assert.deepEqual(d('Short > Long', -0.2, 0.5), { bias: 'bullish', effect: 'Flipped short → long 0.3 BTC' });
  assert.deepEqual(d('Auto-Deleveraging', 1), { bias: 'unclear', effect: 'Auto-Deleveraging' });
}

// 2. one POST per wallet covers all its rows, matched by trade id, newest wallet first
{
  const { calls, fetchImpl } = fakeVenue({ [addr(1)]: [venueFill(1, 'Open Long', '0.0'), venueFill(2, 'Close Long', '0.5', '0.5', '-8.3')], [addr(2)]: [venueFill(3, 'Open Short', '0.0')] });
  const venue = createVenueFills({ fetchImpl, now: () => 2_000_000 });
  const rows = [row(1), row(2), row(3, { addr: addr(2) })];
  await venue.refresh(rows);
  assert.equal(calls.length, 2, 'two wallets, two requests');
  assert.equal(calls[0].url, VENUE); assert.equal(calls[0].type, 'userFillsByTime');
  assert.equal(calls[0].user, addr(2), 'the wallet with the newest row is looked up first');
  assert.deepEqual([calls[1].startTime, calls[1].endTime], [1_001_000 - 2_000, 1_002_000 + 2_000], 'window spans the wallet\'s rows');
  const out = venue.annotate({ state: 'current', rows }).rows;
  assert.deepEqual(out.map(r => [r.venue.state, r.venue.bias, r.venue.effect]), [['matched', 'bullish', 'Opened long 0.5 BTC'], ['matched', 'long-exit', 'Closed long · PnL −$8'], ['matched', 'bearish', 'Opened short 0.5 BTC']]);
  assert.equal(out[1].venue.dir, 'Close Long'); assert.equal(out[1].venue.start_position, 0.5);
  await venue.refresh(rows); assert.equal(calls.length, 2, 'matched rows are never looked up again');
}

// 3. a fill the venue does not return is retried quickly, then with backoff, then reported as not found
{
  let t = 2_000_000;
  const { calls, fetchImpl } = fakeVenue({});
  const venue = createVenueFills({ fetchImpl, now: () => t });
  const rows = [row(1)];
  await venue.refresh(rows); assert.equal(venue.annotate({ rows }).rows[0].venue.state, 'pending');
  t += 4_000; await venue.refresh(rows); assert.equal(calls.length, 1, 'no retry before the first delay');
  t += 1_000; await venue.refresh(rows); assert.equal(calls.length, 2, 'first retry after 5 s');
  t += 19_000; await venue.refresh(rows); assert.equal(calls.length, 2); t += 1_000; await venue.refresh(rows); assert.equal(calls.length, 3, 'second retry after 20 s');
  t += 60_000; await venue.refresh(rows);
  assert.equal(calls.length, 4); assert.equal(venue.annotate({ rows }).rows[0].venue.state, 'not_found');
  t += 60_000; await venue.refresh(rows); assert.equal(calls.length, 4, 'not found is final');
}

// 4. the lookup budget caps requests per minute, and a 429 pauses all lookups for a minute
{
  let t = 2_000_000;
  const { calls, fetchImpl } = fakeVenue({});
  const venue = createVenueFills({ fetchImpl, now: () => t, lookupsPerMinute: 2 });
  const rows = [1, 2, 3, 4].map(n => row(n, { addr: addr(n) }));
  await venue.refresh(rows); assert.equal(calls.length, 2, 'budget of two per minute');
  t += 30_000; await venue.refresh(rows); assert.equal(calls.length, 3, 'half a minute refills one lookup');
  const limited = fakeVenue({ [addr(9)]: 429 }), paused = createVenueFills({ fetchImpl: limited.fetchImpl, now: () => t });
  const hot = [row(2, { addr: addr(9) }), row(1, { addr: addr(8) })];
  await paused.refresh(hot); assert.equal(limited.calls.length, 1, 'a 429 stops the pass');
  assert.match(paused.annotate({ rows: hot }).venue.error, /rate limit/); assert.ok(paused.annotate({ rows: hot }).venue.paused_until_ms > t);
  t += 59_000; await paused.refresh(hot); assert.equal(limited.calls.length, 1, 'still paused');
  t += 2_000; await paused.refresh(hot); assert.ok(limited.calls.length > 1, 'resumes after a minute');
}
// 5. the budget carries fractions: the page polls every 5 s, and each poll must not drop the partial refill
{
  let t = 2_000_000;
  const { calls, fetchImpl } = fakeVenue({});
  const venue = createVenueFills({ fetchImpl, now: () => t, lookupsPerMinute: 20 });
  const rows = Array.from({ length: 200 }, (_, n) => row(n + 1, { addr: addr(n + 1) }));
  await venue.refresh(rows); const burst = calls.length;
  for (let i = 0; i < 24; i++) { t += 5_000; await venue.refresh(rows); }
  assert.equal(calls.length - burst, 40, `two minutes of 5 s polls spend the full 20/min budget, got ${calls.length - burst}`);
}

console.log('hyperliquid venue fills: direction vocabulary, one request per wallet matched by tid, retry then not found, budget and 429 pause passed');
