// Bitcoin chain metrics under Alpha Lab names (2026-11-09): every one of the 500 on-chain definitions in the offline
// snapshot is either rebuildable from Bitview or carries the reason it is not (355 rebuildable when measured against
// Bitview's catalog); search ranks an exact label first; the metric tool resolves a label to its id and returns the
// summary an answer cites; an unknown name suggests the closest ones. Never calls Alpha Lab.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { searchChainMetrics, bitcoinChainTools } from '../research/bitcoin-chain-metrics.mjs';
import { alphalabRecipe } from '../../research/sources/bitview/bitview.mjs';

const onChain = JSON.parse(readFileSync(new URL('../research-reference/alphalab-reference-2026-11-06.json', import.meta.url), 'utf8')).calls.metrics_btc.value.filter(m => m.category === 'On-chain');

test('every on-chain definition is rebuildable or says why; 355 of 500 are rebuildable', () => {
  assert.equal(onChain.length, 500);
  const recipes = onChain.map(m => [m.id, alphalabRecipe(m.id)]);
  assert.deepEqual(recipes.filter(([, r]) => !r).map(([id]) => id), [], 'no on-chain metric is left without a classification');
  assert.equal(recipes.filter(([, r]) => !r.unavailable).length, 355);
  assert.equal(searchChainMetrics({}).coverage.available, 355);
});

test('search ranks an exact label first and marks availability with a reason', () => {
  const r = searchChainMetrics({ query: 'sth sopr' });
  assert.equal(r.rows[0].id, 'sth_sopr');
  const off = searchChainMetrics({ query: 'exchange balance' }).rows.find(x => x.id === 'ex_balance');
  assert.deepEqual([off.available, /entity clustering/.test(off.reason)], [false, true]);
});

test('the metric tool resolves a label and returns the figures an answer cites', async () => {
  const calls = [];
  const fakeBitview = { metric: async ({ id, days }) => { calls.push([id, days]); return { kind: 'onchain_metric', id, unit: 'ratio', how: 'sth_sopr_24h', parts: ['sth_sopr_24h'], rows: [{ date: '2026-11-06', value: 1.01 }, { date: '2026-11-07', value: 0.99 }, { date: '2026-11-08', value: 1 }], note: 'n' }; } };
  const [metric] = bitcoinChainTools(fakeBitview);
  const r = await metric.handler({ metric: 'STH-SOPR', days: 3 });
  assert.deepEqual(calls, [['sth_sopr', 3]]);
  assert.deepEqual([r.label, r.latest, r.latest_date, r.period_high, r.period_high_date, r.period_low, r.period_low_date], ['STH-SOPR', 1, '2026-11-08', 1.01, '2026-11-06', 0.99, '2026-11-07']);
  assert.match(r.presentation_hints.already_displayed, /chart/);
  await assert.rejects(metric.handler({ metric: 'STH SOPR index' }), /closest: .*(sth_sopr|brk_sopr_lthsth_sth)/);
});
