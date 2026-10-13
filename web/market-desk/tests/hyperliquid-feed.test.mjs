import assert from 'node:assert/strict';
import { createHyperliquidFeed } from '../hyperliquid-feed.mjs';

const MIN = 60_000;
const T0 = Date.UTC(2026, 8, 29, 12, 0, 0);
const addr = n => '0x' + String(n).padStart(40, '0');
const json = body => new Response(JSON.stringify(body), { status: 200 });
const eventsBody = ts => ({ now_ms: ts, window: '24h', note: 'n', events: [{ id: 1, ts_ms: ts, read_gap_s: 60, addr: addr(1), label: '', event: 'CLOSED', coin: 'BTC', side: 'long', delta_usd: 5e5, notional_after: 0, anchored: true }] });
const booksBody = ts => ({ now_ms: ts, window: '', note: '', books: [{ addr: addr(2), label: '', tier: 'whale', gross_usd: 1e6, net_usd: 2e5, long_usd: 6e5, short_usd: 4e5, read_ms: ts }] });

// Route by path; each path has a queue of responders, the last one repeats.
function harness(routes, opts = {}) {
  const clock = { t: T0 };
  const calls = [];
  const fetchImpl = async url => {
    const path = new URL(url).pathname;
    calls.push(path);
    const queue = routes[path];
    const item = queue.length > 1 ? queue.shift() : queue[0];
    const value = typeof item === 'function' ? await item() : item;
    if (value instanceof Error) throw value;
    return value instanceof Response ? value : json(value);
  };
  const feed = createHyperliquidFeed({ fetchImpl, now: () => clock.t, cacheMs: 20_000, ...opts });
  const poll = async () => { await feed.read(); await feed.settled(); return feed.read(); };
  return { feed, clock, calls, poll, advance: ms => { clock.t += ms; } };
}

// Per-lane state: one lane failing does not turn the other stale, and fetched_at is per lane.
{
  const h = harness({
    '/api/v2/book_events': [() => eventsBody(T0), new Error('events down')],
    '/api/v2/books': [() => booksBody(T0)],
  });
  const first = await h.poll();
  assert.equal(first.events.state, 'current');
  assert.equal(first.books.state, 'current');
  assert.equal(first.fetched_at_ms, T0);
  h.advance(30_000);
  await h.feed.read();
  await h.feed.settled();
  const second = await h.feed.read();
  assert.equal(second.events.state, 'stale', 'failed lane keeps its last rows but says stale');
  assert.equal(second.events.rows.length, 1);
  assert.equal(second.events.fetched_at_ms, T0, 'stale lane keeps its own old fetch time');
  assert.equal(second.books.state, 'current');
  assert.equal(second.books.fetched_at_ms, T0 + 30_000, 'the healthy lane advances on its own');
  assert.equal(second.events.error, 'events down');
}

// A stale lane expires to unavailable after its max age, and fetched_at_ms is no longer "now".
{
  const h = harness({
    '/api/v2/book_events': [() => eventsBody(T0), new Error('down')],
    '/api/v2/books': [() => booksBody(T0), new Error('down')],
  }, { laneMaxAgeMs: 10 * MIN });
  await h.poll();
  h.advance(30_000);
  const stale = await h.poll();
  assert.equal(stale.events.state, 'stale');
  assert.equal(stale.books.state, 'stale');
  assert.equal(stale.fetched_at_ms, T0, 'top-level fetched_at is the newest good lane read, not the attempt time');
  h.advance(11 * MIN);
  const expired = await h.poll();
  assert.equal(expired.events.state, 'unavailable');
  assert.deepEqual(expired.events.rows, [], 'expired lane no longer serves rows');
  assert.equal(expired.books.state, 'unavailable');
  assert.equal(expired.fetched_at_ms, null, 'no usable lane means no fetched_at');
}

// Cached snapshot is served immediately while a refresh is in flight; refresh is single-flight.
{
  let release;
  const gate = new Promise(resolve => { release = resolve; });
  const h = harness({
    '/api/v2/book_events': [() => eventsBody(T0), async () => { await gate; return eventsBody(T0 + 30_000); }],
    '/api/v2/books': [() => booksBody(T0), async () => { await gate; return booksBody(T0 + 30_000); }],
  });
  await h.poll();
  h.advance(30_000);
  const raced = await Promise.race([h.feed.read(), new Promise(resolve => setTimeout(() => resolve('blocked'), 200))]);
  assert.notEqual(raced, 'blocked', 'read() must not wait for the refresh');
  assert.equal(raced.events.fetched_at_ms, T0);
  await h.feed.read();
  assert.equal(h.calls.length, 4, 'two lanes fetched once each for the second refresh (single-flight)');
  release();
  await h.feed.settled();
  assert.equal((await h.feed.read()).events.fetched_at_ms, T0 + 30_000);
}

// Byte cap applies to a chunked body without content-length.
{
  const stream = new ReadableStream({ pull(controller) { controller.enqueue(new Uint8Array(400_000)); } });
  const h = harness({
    '/api/v2/book_events': [new Response(stream)],
    '/api/v2/books': [() => booksBody(T0)],
  });
  const view = await h.poll();
  assert.equal(view.events.state, 'unavailable');
  assert.match(view.events.error, /too large/);
  assert.equal(view.books.state, 'current');
}

console.log('hyperliquid-feed: per-lane freshness, lane max age, cached serve while refreshing, chunked byte cap passed');
