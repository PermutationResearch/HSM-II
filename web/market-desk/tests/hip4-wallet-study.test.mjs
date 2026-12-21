import test from 'node:test';
import assert from 'node:assert/strict';
import { compareWalletSignals } from '../research/hip4-wallet-study.mjs';

test('scores only matured training outcomes and uses the same holdout observations', () => {
  const rows = Array.from({length: 40}, (_, i) => ({ at: i * 1000, wallet: i % 2 ? 'a' : 'b', side: 'buy', price: i % 2 ? 0.4 : 0.6 }));
  const result = compareWalletSignals(rows, { split: 25000, horizonMs: 1000, maxWaitMs: 1000, minSamples: 2 });
  assert.equal(result.training.samples, 24, 'the outcome at the split is excluded from training');
  assert.ok(result.holdout.samples > 0);
  assert.equal(result.holdout.baseline.samples, result.holdout.wallet.samples);
  assert.ok(result.holdout.wallet.mse < result.holdout.baseline.mse, 'wallet identities recover the planted pattern');
  const changed = rows.map(r => r.at < 25000 ? r : {...r, price: 0.5});
  assert.deepEqual(result.training, compareWalletSignals(changed, { split: 25000, horizonMs: 1000, maxWaitMs: 1000, minSamples: 2 }).training);
});

test('missing wallet identities do not become a shared wallet', () => {
  const rows = Array.from({length: 30}, (_, i) => ({at:i*1000,wallet:null,side:'buy',price:0.5}));
  const result = compareWalletSignals(rows, { split: 15000, horizonMs: 1000, maxWaitMs: 1000, minSamples: 2 });
  assert.equal(result.holdout.samples, 0);
  assert.equal(result.holdout.wallet.mse, null);
});
