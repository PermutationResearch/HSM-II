import assert from 'node:assert/strict';
import { createForecastFeed, parseForecast } from '../forecast-feed.mjs';

const HOUR = 3_600_000;
const T0 = Date.UTC(2026, 8, 29, 12, 0, 0);
const table = rows => `<table>${rows.map(([pair, score]) => `<tr><td>${pair}</td><td>${score}</td></tr>`).join('')}</table>`;
const page = ({ bull = [['BTCUSDT', '4.5'], ['ETHUSDT', '2.25']], bear = [['SOLUSDT', '-3.1']] } = {}) =>
  `<html><body><h1>Bearish</h1>${table([['Pair', 'Score'], ...bear])}<h1>Bullish</h1>${table(bull)}</body></html>`;

// parseForecast
{
  const parsed = parseForecast(page({ bull: [['BTCUSDT', '4.5'], ['XYZUSDT', '-1'], ['bad', '2']] }));
  assert.deepEqual(parsed.bullish, [{ pair: 'BTCUSDT', coin: 'BTC', score: 4.5 }], 'wrong-sign and malformed rows are skipped');
  assert.deepEqual(parsed.bearish, [{ pair: 'SOLUSDT', coin: 'SOL', score: -3.1 }]);
  assert.throws(() => parseForecast('<h1>Bearish</h1>' + table([['SOLUSDT', '-1']])), /bullish table missing/);
  assert.throws(() => parseForecast(page({ bear: [] })), /bearish rows missing/);
}

function harness(script, opts = {}) {
  const clock = { t: T0 };
  const queue = [...script];
  const calls = [];
  const fetchImpl = async url => {
    calls.push(String(url));
    const item = queue.length > 1 ? queue.shift() : queue[0];
    const value = typeof item === 'function' ? await item() : item;
    if (value instanceof Error) throw value;
    return value instanceof Response ? value : new Response(value, { status: 200 });
  };
  const feed = createForecastFeed({ fetchImpl, now: () => clock.t, ...opts });
  const poll = async () => { await feed.read(); await feed.settled(); return feed.read(); };
  return { feed, clock, calls, poll, advance: ms => { clock.t += ms; } };
}

// Happy path, then staleness and the 36 h expiry.
{
  const h = harness([page(), new Error('source down')]);
  const first = await h.poll();
  assert.equal(first.state, 'current');
  assert.equal(first.bullish.length, 2);
  assert.equal(first.retrieved_at_ms, T0);
  assert.equal(first.is_current_day, true);
  assert.equal(first.list_day_utc, '2026-09-29');
  h.advance(10 * HOUR);   // 22:00 UTC; refresh due, source fails
  const stale = await h.poll();
  assert.equal(stale.state, 'stale');
  assert.equal(stale.error, 'source down');
  assert.equal(stale.bullish.length, 2, 'list is kept while stale');
  assert.equal(stale.is_current_day, true);
  h.advance(4 * HOUR);    // next day 02:00 UTC; the list is yesterday's
  const yesterday = await h.poll();
  assert.equal(yesterday.state, 'stale');
  assert.equal(yesterday.is_current_day, false, 'a list from the previous UTC day is not presented as today\'s');
  assert.equal(yesterday.list_day_utc, '2026-09-29');
  h.advance(23 * HOUR);   // 37 h after retrieval
  const expired = await h.poll();
  assert.equal(expired.state, 'unavailable', 'a list older than 36 h stops being served');
  assert.deepEqual(expired.bullish, []);
  assert.deepEqual(expired.bearish, []);
  assert.equal(expired.retrieved_at_ms, T0, 'the last retrieval time stays visible');
}

// Before the source's rollover window closes, the previous day's list still counts as current.
{
  const h = harness([page()]);
  h.clock.t = Date.UTC(2026, 8, 29, 23, 50, 0);
  await h.poll();
  h.advance(12 * 60_000);   // 00:02 UTC next day
  assert.equal((await h.feed.read()).is_current_day, true, 'inside the five-minute rollover window');
  await h.feed.settled();
}

// Initial failure is unavailable; cached list is served while a refresh runs.
{
  const h = harness([new Error('nope')]);
  const view = await h.poll();
  assert.equal(view.state, 'unavailable');
  assert.equal(view.retrieved_at_ms, null);

  let release;
  const gate = new Promise(resolve => { release = resolve; });
  const g = harness([page(), async () => { await gate; return page({ bull: [['DOGEUSDT', '1']] }); }]);
  await g.poll();
  g.advance(31 * 60_000);
  const raced = await Promise.race([g.feed.read(), new Promise(resolve => setTimeout(() => resolve('blocked'), 200))]);
  assert.notEqual(raced, 'blocked', 'read() must not wait for the refresh');
  assert.equal(raced.bullish[0].coin, 'BTC');
  release();
  await g.feed.settled();
  assert.equal((await g.feed.read()).bullish[0].coin, 'DOGE');
}

// Byte cap for chunked bodies without content-length.
{
  const stream = new ReadableStream({ pull(controller) { controller.enqueue(new Uint8Array(100_000)); } });
  const h = harness([new Response(stream)]);
  const view = await h.poll();
  assert.equal(view.state, 'unavailable');
  assert.match(view.error, /too large/);
}

console.log('forecast-feed: parse, stale then 36 h expiry, current-day flag, cached serve while refreshing, chunked byte cap passed');
