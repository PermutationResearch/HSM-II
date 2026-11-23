import { test } from 'node:test';
import assert from 'node:assert/strict';
import { observationFreshness } from '../research/workspace-freshness.mjs';
import { monitorReviewStatus } from '../research/workspace-monitor.mjs';

test('only sampled Trenches rules get a freshness assessment', () => {
  const features = [{ id: 'price' }];
  assert.equal(observationFreshness('trenches', features, { at: 101 }, 1000).status, 'fresh');
  assert.equal(observationFreshness('trenches', features, { at: 99 }, 1000).status, 'stale');
  assert.equal(observationFreshness('trenches', features, null, 1000).status, 'unknown');
  assert.equal(observationFreshness('trenches', features, { at: 1001 }, 1000).status, 'unknown');
  assert.equal(observationFreshness('trenches', [{ id: 'price', transform: 'rsi' }], { at: 1 }, 1000).status, 'unassessed');
  assert.equal(observationFreshness('thelma', features, { at: 1 }, 1000).status, 'unassessed');
});

test('monitor distinguishes a stale observation from a failed review', () => {
  assert.equal(monitorReviewStatus({ signals: [{ status: 'observed', observation_freshness: { status: 'stale' } }] }, null), 'observation_stale');
  assert.equal(monitorReviewStatus({ signals: [{ status: 'error', observation_freshness: { status: 'stale' } }] }, null), 'partial');
});

test('monitor does not report waiting forward observations as complete', () => {
  const waiting={status:'awaiting_forward_data'},observed={status:'observed',observation_freshness:{status:'fresh'}};
  assert.equal(monitorReviewStatus({signals:[waiting]},null),'awaiting_forward_data');
  assert.equal(monitorReviewStatus({signals:[waiting,observed]},null),'partial');
  assert.equal(monitorReviewStatus({signals:[waiting]},{rows_with_available_facts:0}),'source_no_usable_observations');
  assert.equal(monitorReviewStatus({signals:[observed]},null),'ok');
});

test('a fresh observation does not verify a legacy calculation version', () => {
  const legacy={status:'observed',calculation_version:'unverified_legacy',observation_freshness:{status:'fresh'}};
  assert.equal(monitorReviewStatus({signals:[legacy]},null),'unverified_legacy');
  assert.equal(monitorReviewStatus({signals:[{...legacy,observation_freshness:{status:'stale'}}]},null),'observation_stale');
  assert.equal(monitorReviewStatus({signals:[legacy,{status:'error'}]},null),'partial');
});
