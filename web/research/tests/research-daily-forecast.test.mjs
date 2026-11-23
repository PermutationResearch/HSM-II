// The daily crypto forecast read from the local desk server: checked shape, local-only, plain failures.
import test from 'node:test';
import assert from 'node:assert/strict';
import { forecastUrl, readDailyForecast } from '../sources/daily-forecast/daily-forecast.mjs';

const body = { schema: 'daily-forecast/v1', source: 'https://stats.example/forecast/', list_day_utc: '2026-11-08', is_current_day: true, state: 'current', retrieved_at_ms: 1000, next_refresh_at_ms: 2000,
  bullish: [{ pair: 'SQQQUSDT', coin: 'SQQQ', score: 20 }, { pair: 'BADUSDT', coin: 'BAD', score: -5 }], bearish: [{ pair: 'TQQQUSDT', coin: 'TQQQ', score: -20 }, { pair: 'XUSDT', coin: 'X', score: 500 }] };
const fake = (value, status = 200) => async url => { fake.last = String(url); return new Response(typeof value === 'string' ? value : JSON.stringify(value), { status }); };

test('the forecast is read from the local desk server and its lists are checked', async () => {
  const f = await readDailyForecast({ base: 'http://127.0.0.1:8123', fetchImpl: fake(body), now: () => 61_000 });
  assert.equal(fake.last, 'http://127.0.0.1:8123/api/hyperliquid/forecast');
  assert.equal(f.kind, 'daily_forecast');
  assert.deepEqual(f.bullish, [{ pair: 'SQQQUSDT', coin: 'SQQQ', score: 20 }], 'a negative score on the bullish side is dropped');
  assert.deepEqual(f.bearish, [{ pair: 'TQQQUSDT', coin: 'TQQQ', score: -20 }], 'an out-of-range score is dropped');
  assert.equal(f.age_ms, 60_000);
  assert.match(f.note, /not a signal/);
});

test('only a local desk server is read, and unexpected answers fail plainly', async () => {
  assert.throws(() => forecastUrl('https://stats.example'), /local desk server only/);
  await assert.rejects(readDailyForecast({ base: 'http://127.0.0.1:8123', fetchImpl: fake('nope', 503) }), /unavailable \(HTTP 503\)/);
  await assert.rejects(readDailyForecast({ base: 'http://127.0.0.1:8123', fetchImpl: fake({ schema: 'other' }) }), /unexpected forecast shape/);
  await assert.rejects(readDailyForecast({ base: 'http://127.0.0.1:8123', fetchImpl: fake('x'.repeat(200_001)) }), /larger than expected/);
});
