import test from 'node:test';
import assert from 'node:assert/strict';
import { createBackpackPerps } from '../sources/backpack-perps/backpack-perps.mjs';

const NOW = Date.parse('2026-11-15T00:00:00Z');

test('funding accepts explicit UTC, offsets and bare UTC timestamps without dropping payments', async () => {
  const rows = [
    { intervalEndTimestamp: '2026-11-14T20:00:00Z', fundingRate: '0.0001' },
    { intervalEndTimestamp: '2026-11-14T23:00:00+02:00', fundingRate: '0.0001' },
    { intervalEndTimestamp: '2026-11-14T22:00:00', fundingRate: '0.0001' },
  ];
  const r = await createBackpackPerps({ now: () => NOW, fetchImpl: async () => new Response(JSON.stringify(rows)) }).funding({ symbol: 'BTC' });
  assert.equal(r.history.length, 3);
  assert.equal(r.history[0].time, Date.parse('2026-11-14T20:00:00Z') / 1000);
  assert.equal(r.interval_hours, 1);
  assert.equal(r.mean_annualized_pct, 87.6);
});

test('one Backpack payment has no inferred annualized rate', async () => {
  const r = await createBackpackPerps({ now: () => NOW, fetchImpl: async () => new Response(JSON.stringify([{ intervalEndTimestamp: '2026-11-14T22:00:00', fundingRate: '0.0001' }])) }).funding({ symbol: 'BTC' });
  assert.equal(r.interval_hours, null);
  assert.equal(r.mean_annualized, null);
});
