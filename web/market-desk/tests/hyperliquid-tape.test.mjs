import assert from 'node:assert/strict';
import { createHyperliquidTape, readCappedText } from '../hyperliquid-tape.mjs';

const MIN = 60_000;
const T0 = Date.UTC(2026, 8, 29, 12, 0, 0);
const addr = n => '0x' + String(n).padStart(40, '0');
const fill = (tid, over = {}) => ({ tid: String(tid), ts_ms: T0 - 1_000, addr: addr(1), side: 'buy', coin: 'BTC', px: 65000, sz: 1, usd: 65_000,
  label: '', tier: 'whale', bot: false, kind: 'fill', effect: 'added', pos_after_usd: 1, anchor_state: 'anchored', ...over });
const page = (rows, next, more = false) => ({ rows, next: { after_ts_ms: next[0], after_tid: String(next[1]) }, more });
const json = body => new Response(JSON.stringify(body), { status: 200, headers: { 'content-type': 'application/json' } });

// Scripted source: each call takes the next scripted item (a body, a function of the query, or an Error).
function harness(script, { pollMs = 3_000 } = {}) {
  const clock = { t: T0 };
  const calls = [];
  const queue = [...script];
  const fetchImpl = async url => {
    const query = Object.fromEntries(new URL(url).searchParams);
    calls.push(query);
    const item = queue.shift();
    if (item === undefined) throw new Error('script exhausted');
    const value = typeof item === 'function' ? await item(query) : item;
    if (value instanceof Error) throw value;
    return value instanceof Response ? value : json(value);
  };
  const tape = createHyperliquidTape({ fetchImpl, now: () => clock.t, pollMs });
  // read(), then wait for any background refresh, then read again for the settled view.
  const poll = async () => { await tape.read(); await tape.settled?.(); return tape.read(); };
  const advance = ms => { clock.t += ms; };
  return { tape, clock, calls, poll, advance };
}

// 1. Cursor moving backwards resets the cursor, clears rows, reports the error once, then recovers.
{
  const h = harness([
    page([fill(10)], [T0 - 1_000, 10]),
    page([], [T0 - 60_000, 5]),               // source rewound
    page([fill(6, { ts_ms: T0 - 59_000 })], [T0 - 59_000, 6]),
  ]);
  const first = await h.poll();
  assert.equal(first.rows.length, 1, 'first poll stores the fill');
  h.advance(3_000);
  const rewound = await h.poll();
  assert.match(rewound.error ?? '', /backwards/, 'the rewind is reported');
  assert.equal(rewound.rows.length, 0, 'rows from before the rewind are cleared');
  assert.equal(rewound.restart_reason, 'cursor_backwards');
  h.advance(3_000);
  const recovered = await h.poll();
  assert.equal(recovered.error, null, `tape must recover after one bad cycle, got: ${recovered.error}`);
  assert.equal(recovered.rows.length, 1, 'rows flow again after recovery');
  assert.notEqual(recovered.state, 'unavailable');
  assert.equal(Number(h.calls[2].after_ts_ms), h.clock.t - 15 * MIN, 'recovery request restarts from now minus the lookback');
}

// 2. A cursor left frozen while nobody was reading jumps to now minus the lookback and says how much was skipped.
{
  const h = harness([page([fill(10)], [T0 - 2_000, 10]), page([], [T0 + 20 * MIN - 1_000, 11])]);
  await h.poll();
  h.advance(20 * MIN);
  const view = await h.poll();
  assert.equal(Number(h.calls[1].after_ts_ms), h.clock.t - 15 * MIN, 'stale cursor is replaced, not paged through');
  assert.equal(view.skipped_gap_ms, 5 * MIN + 2_000, 'skipped gap is exposed');
  assert.equal(view.restart_reason, 'stale_cursor');
}

// 3. Catch-up fetches a bounded number of pages per refresh.
{
  const endless = q => page([fill(Number(q.after_tid) + 1, { ts_ms: T0 - 500 })], [T0 - 500, Number(q.after_tid) + 1], true);
  const h = harness([endless, endless, endless, endless, endless, endless]);
  const view = await h.poll();
  assert.equal(h.calls.length, 4, 'four pages per refresh while more is true');
  assert.equal(view.state, 'catching_up');
  assert.equal(view.rows.length, 4);
  const h2 = harness([page([fill(1)], [T0 - 900, 1], true), page([fill(2)], [T0 - 800, 2], false)]);
  const done = await h2.poll();
  assert.equal(h2.calls.length, 2, 'paging stops when the source says there is no more');
  assert.equal(done.state, 'current');
}

// 4. A later copy of the same tid updates its fields; an anchoring copy never downgrades an anchored one.
{
  const h = harness([
    page([fill(7, { anchor_state: 'anchoring', effect: null })], [T0 - 1_000, 7]),
    page([], [T0 - 1_000, 7]),                                                        // trailing re-query finds nothing
    page([fill(7, { anchor_state: 'anchored', effect: 'opened long', pos_after_usd: 65_000 }), fill(8, { ts_ms: T0 })], [T0, 8]),
    page([fill(7, { anchor_state: 'anchoring', effect: null })], [T0, 8]),
  ]);
  const first = await h.poll();
  assert.equal(first.rows[0].anchor_state, 'anchoring');
  h.advance(3_000);
  const second = await h.poll();
  const row7 = second.rows.find(row => row.tid === '7');
  assert.equal(second.rows.length, 2);
  assert.equal(row7.anchor_state, 'anchored', 'the later copy of tid 7 replaces the anchoring one');
  assert.equal(row7.effect, 'opened long');
  assert.equal(row7.pos_after_usd, 65_000);
  h.advance(3_000);
  const third = await h.poll();
  assert.equal(third.rows.find(row => row.tid === '7').anchor_state, 'anchored', 'no downgrade back to anchoring');
}

// 4b. A still-anchoring recent row is re-queried through a trailing window even if the source never re-sends it on the cursor.
{
  const h = harness([
    page([fill(7, { anchor_state: 'anchoring', effect: null })], [T0 - 1_000, 7]),
    page([], [T0 - 1_000, 7]),                                                        // first refresh: trailing re-query finds nothing new
    page([], [T0 - 1_000, 7]),                                                        // second refresh: main poll, nothing new
    q => page([fill(7, { anchor_state: 'anchored', effect: 'added' })], [T0, 7]),     // second refresh: trailing re-query
  ]);
  await h.poll();
  h.advance(3_000);
  const view = await h.poll();
  assert.equal(h.calls.length, 4, 'exactly one extra request per refresh for the trailing window');
  assert.equal(Number(h.calls[3].after_ts_ms), h.clock.t - 2 * MIN);
  assert.equal(view.rows[0].anchor_state, 'anchored');
}

// 5. Fills timestamped in the future are kept and flagged, not dropped; they do not define the latest-fill age.
{
  const h = harness([page([fill(1), fill(2, { ts_ms: T0 + 10 * MIN })], [T0 + 10 * MIN, 2])]);
  const view = await h.poll();
  assert.equal(view.rows.length, 2, 'future-stamped fill is retained');
  assert.equal(view.rows.find(row => row.tid === '2').ts_future, true);
  assert.equal(view.rows.find(row => row.tid === '1').ts_future, false);
  assert.equal(view.latest_fill_ms, T0 - 1_000, 'latest fill ignores the flagged row');
}

// 6. read() serves the cached snapshot immediately while a refresh is in flight, and refreshes are single-flight.
{
  let release;
  const gate = new Promise(resolve => { release = resolve; });
  const h = harness([page([fill(1)], [T0 - 1_000, 1]), async () => { await gate; return page([fill(2)], [T0, 2]); }]);
  await h.poll();
  h.advance(3_000);
  const raced = await Promise.race([h.tape.read(), new Promise(resolve => setTimeout(() => resolve('blocked'), 200))]);
  assert.notEqual(raced, 'blocked', 'read() must not wait for the in-flight refresh');
  assert.equal(raced.rows.length, 1, 'cached rows are served while refreshing');
  await h.tape.read();
  assert.equal(h.calls.length, 2, 'concurrent reads share one upstream request');
  release();
  await h.tape.settled();
  assert.equal((await h.tape.read()).rows.length, 2, 'refresh result shows up afterwards');
}

// 7. States: failure with rows is stale (not unavailable); failure without rows is unavailable; quiet market is not a source failure.
{
  const h = harness([page([fill(1)], [T0 - 1_000, 1]), new Error('boom')]);
  await h.poll();
  h.advance(3_000);
  const failed = await h.poll();
  assert.equal(failed.state, 'stale');
  assert.equal(failed.error, 'boom');
  assert.equal(failed.rows.length, 1, 'rows survive one failed poll');

  const cold = harness([new Error('down')]);
  const unavailable = await cold.poll();
  assert.equal(unavailable.state, 'unavailable');
  assert.deepEqual(unavailable.rows, []);

  const quiet = harness([page([fill(1, { ts_ms: T0 - 10 * MIN })], [T0 - 10 * MIN, 1])]);
  const view = await quiet.poll();
  assert.equal(view.state, 'quiet', 'source fetched OK but no fills for ten minutes is a quiet market');
  assert.equal(view.error, null);

  const idle = harness([page([fill(1)], [T0 - 1_000, 1]), page([], [T0 - 1_000, 1])]);
  await idle.poll();
  idle.advance(2 * MIN);
  const cached = await idle.tape.read();
  assert.equal(cached.state, 'stale', 'a snapshot whose last fetch is old is labelled stale, not current');
  await idle.tape.settled();
}

// 8. Byte cap: a chunked body with no content-length is aborted once it exceeds the cap.
{
  let pulled = 0;
  let cancelled = false;
  const body = new ReadableStream({
    pull(controller) { pulled++; controller.enqueue(new Uint8Array(100_000)); },
    cancel() { cancelled = true; },
  });
  await assert.rejects(() => readCappedText(new Response(body), 250_000), /too large/);
  assert.equal(cancelled, true, 'the stream is cancelled');
  assert.ok(pulled <= 4, `must stop reading soon after the cap, pulled ${pulled} chunks`);
  await assert.rejects(() => readCappedText(new Response('x', { headers: { 'content-length': '999999999' } }), 1_000), /too large/);
  assert.equal(await readCappedText(new Response('héllo'), 1_000), 'héllo');

  const stream = new ReadableStream({ pull(controller) { controller.enqueue(new Uint8Array(200_000)); } });
  const h = harness([new Response(stream)]);
  const view = await h.poll();
  assert.match(view.error ?? '', /too large/);
  assert.equal(view.state, 'unavailable');
}

// 9. The payload carries the numbers the page prints.
{
  const view = await harness([page([], [T0 - 1_000, 1])]).poll();
  assert.equal(view.min_usd, 10_000);
  assert.equal(view.max_rows, 400);
  assert.equal(view.lookback_ms, 15 * MIN);
  assert.equal(view.state, 'empty');
}

console.log('hyperliquid-tape: cursor reset, stale-cursor jump, bounded catch-up, upsert by tid, trailing re-query, future rows, cached serve, stale/quiet/unavailable states, byte cap passed');
