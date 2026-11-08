import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { openHarnessStore } from '../harness-store.mjs';
import { poolObs, quoteObs } from './harness-fixtures.mjs';
import { loadDataset } from '../research/common-data.mjs';

test('forward review explains an excluded sampled pool without adding a signal observation', () => {
  const dir = mkdtempSync(join(tmpdir(), 'forward-diagnostics-'));
  try {
    const path = join(dir, 'journal.sqlite'), store = openHarnessStore(path);
    const now = Math.floor(Date.now() / 1000), at = now - 400;
    store.record([{ ...quoteObs({ at, mid: 100 }), source: 'robinhood/rhj/prices' },
      { ...poolObs({ at, mid: 98 }), source: 'robinhood-chain/eth_call' }]);
    store.close();
    const dataset = loadDataset('trenches', { symbol: 'NVDA', from: now - 10000, to: now, observe_after: now - 1000 }, { trenches: path });
    const sample = dataset.source_coverage.forward_sampling.last_sample;
    assert.equal(sample.at, at);
    assert.equal(sample.eligible, false);
    assert.deepEqual({sampled:dataset.source_coverage.forward_sampling.sampled,eligible:dataset.source_coverage.forward_sampling.eligible,rejected:dataset.source_coverage.forward_sampling.rejected},{sampled:1,eligible:0,rejected:1});
    assert.match(sample.reasons.join(' '), /pool .*bps from Robinhood quote/);
    assert.equal(dataset.rows.length, 0, 'rejected sample must not become a signal observation');
    const next = at + 301, reopened = openHarnessStore(path);
    reopened.record([{ ...quoteObs({ at: next, mid: 100 }), source: 'robinhood/rhj/prices' },
      { ...poolObs({ at: next, mid: 100 }), source: 'robinhood-chain/eth_call' }]);
    reopened.close();
    const later = loadDataset('trenches', { symbol: 'NVDA', from: now - 10000, to: now, observe_after: now - 1000 }, { trenches: path });
    assert.deepEqual(later.source_coverage.forward_sampling.last_sample, { at: next, eligible: true, reasons: [] });
    assert.deepEqual({sampled:later.source_coverage.forward_sampling.sampled,eligible:later.source_coverage.forward_sampling.eligible,rejected:later.source_coverage.forward_sampling.rejected},{sampled:2,eligible:1,rejected:1});
    assert.equal(later.rows.length, 1, 'eligible sample remains available to the rule');
  } finally { rmSync(dir, { recursive: true, force: true }); }
});
