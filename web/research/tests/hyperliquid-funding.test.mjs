import test from 'node:test';
import assert from 'node:assert/strict';
import { createHyperliquidPerps } from '../sources/hyperliquid-perps/hyperliquid-perps.mjs';

const NOW = Date.parse('2026-11-15T00:00:00Z'), HOUR = 3600_000;
function reader(history, requests = []) {
  return createHyperliquidPerps({ now: () => NOW, fetchImpl: async (_url, init) => {
    const body = JSON.parse(init.body);requests.push(body);
    const result = body.type === 'fundingHistory' ? history.filter(row => row.time == null || !Number.isFinite(Number(row.time)) || Number(row.time) >= body.startTime && Number(row.time) <= (body.endTime ?? NOW)).slice(0, 500) : [];
    return new Response(JSON.stringify(result));
  } });
}

test('Hyperliquid reads beyond one history page and records requested and actual hourly coverage', async () => {
  const history = Array.from({ length: 90 * 24 + 1 }, (_, i) => ({ time: NOW - 90 * 24 * HOUR + i * HOUR, fundingRate: '0.0001', premium: '0' })), requests = [];
  const r = await reader(history, requests).funding({ coin: 'BTC', days: 90 });
  assert.equal(r.history.length, history.length, 'the 500-row API cap cannot truncate a 90-day request');
  assert.equal(r.coverage.requested_from, history[0].time / 1000);
  assert.equal(r.coverage.requested_to, NOW / 1000);
  assert.equal(r.coverage.first_payment, history[0].time / 1000);
  assert.equal(r.coverage.last_payment, NOW / 1000);
  assert.equal(r.coverage.pages, requests.filter(r => r.type === 'fundingHistory').length);
  assert.equal(r.coverage.partial, false);
  assert.equal(r.coverage.missing_intervals, 0);
  assert.equal(r.interval_hours, 1);
  assert.equal(r.unit, 'decimal per payment');
  assert.equal(r.rate_type, 'realized');
  assert.equal(r.mean_annualized_pct, 87.6);
});

test('invalid rates and timestamps cannot become zero payments or corrupt current time', async () => {
  const history = [
    { time: NOW - 2 * HOUR, fundingRate: '0' },
    { time: NOW - HOUR, fundingRate: null },
    { time: NOW, fundingRate: '' },
    { time: null, fundingRate: '0.0001' },
    { time: 'invalid', fundingRate: '0.0001' },
  ];
  const r = await reader(history).funding({ coin: 'BTC', days: 1 });
  assert.deepEqual(r.history.map(({ time, rate }) => ({ time, rate })), [{ time: (NOW - 2 * HOUR) / 1000, rate: 0 }]);
  assert.equal(r.current.time, (NOW - 2 * HOUR) / 1000);
  assert.equal(r.coverage.partial, true);
});

test('missing hourly observations are visible coverage gaps', async () => {
  const r = await reader([{ time: NOW - 3 * HOUR, fundingRate: '0.0001' }, { time: NOW - HOUR, fundingRate: '0.0001' }]).funding({ coin: 'BTC', days: 1 });
  assert.equal(r.coverage.missing_intervals, 1);
  assert.equal(r.coverage.partial, true);
});
