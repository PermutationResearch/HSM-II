// Reference check (owner, 2026-11-12): a series the chat computes is compared with a trusted outside series of the same
// quantity (correlation and tracking error over shared timestamps), against thresholds fixed ahead of time, and the
// result travels with the evidence row. First use: realized vol from the Thalex index vs Deribit's historical volatility.
import test from 'node:test';
import assert from 'node:assert/strict';
import { referenceCheck } from '../research/reference-check.mjs';
import { thalexTools, rollingRealizedVol } from '../research/thalex-options.mjs';
import { market, NOW } from './thalex-fixture.mjs';

const hours = n => Array.from({ length: n }, (_, i) => 1794000000000 + i * 3600_000);

test('rho and TE over shared timestamps, judged against the fixed thresholds', () => {
  const ts = hours(100), ours = ts.map((t, i) => [t, 40 + Math.sin(i / 7) * 5]);
  const close = referenceCheck({ series: 'realized_vol', ours, reference: ours.map(([t, v], i) => [t, v + 0.3 + (i % 2 ? 0.1 : -0.1)]), referenceSource: 'ref' });
  assert.equal(close.status, 'pass');
  assert.equal(close.n, 100);
  assert.equal(close.mean_gap, -0.3);
  const unrelated = referenceCheck({ series: 'realized_vol', ours, reference: ours.map(([t], i) => [t, 40 + Math.cos(i / 3) * 5]), referenceSource: 'ref' });
  assert.equal(unrelated.status, 'fail');
  assert.equal(referenceCheck({ series: 'realized_vol', ours: ours.slice(0, 10), reference: ours, referenceSource: 'ref' }).status, 'not_checked', 'too few shared points');
  assert.throws(() => referenceCheck({ series: 'nope', ours, reference: ours }), /No reference thresholds/);
});

test('the term structure carries its realized-vol check, and a failed check marks it unverified', async () => {
  const base = market(), t0 = NOW / 1000, rows = Array.from({ length: 31 * 24 }, (_, i) => { const c = 70000 * Math.exp(0.004 * Math.sin(i / 5) + 0.002 * Math.sin(i / 1.3)); return [Math.floor(t0) - (31 * 24 - i) * 3600, c, c, c, c]; });
  const thalex = { ...base, indexHistory: async () => ({ index: rows }) }, ours = rollingRealizedVol(rows, 15);
  const run = async hv => Object.fromEntries(thalexTools(thalex, { now: () => NOW, deribit: { get: async m => (m === 'get_historical_volatility' ? hv : []) } }).map(x => [x.name, x.handler])).vol_term_structure({ exchange: 'thalex' });
  const good = await run(ours.map(([t, v]) => [t, v + 0.2]));
  assert.equal(good.realized_vol_reference_check.status, 'pass', JSON.stringify(good.realized_vol_reference_check));
  assert.equal(good.realized_vol_verified, undefined);
  const bad = await run(ours.map(([t, v], i) => [t, v * (1 + 0.5 * Math.cos(i / 9))]));
  assert.equal(bad.realized_vol_reference_check.status, 'fail');
  assert.equal(bad.realized_vol_verified, false);
});
