import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { openHarnessStore } from '../harness-store.mjs';
import { monitorResearch } from '../research-forward.mjs';
import { publishForward } from '../research-forward-file.mjs';
import { readPublicResearch } from '../research-public.mjs';
import { poolObs, quoteObs } from './harness-fixtures.mjs';

const start = Date.parse('2026-09-01T14:00:00Z') / 1000;
const report = { schema: 'market-desk-research/v1', status: 'exploratory', symbol: 'NVDA', generated_at: start - 10,
  interval: { from: start - 10000, to: start - 20, split: start - 3000, horizon_seconds: 3600 },
  coverage: {}, baseline: { train: {}, holdout: {} }, selection: { id: 4, rule: { feature: 'pool_quote_gap_bps', op: '<=', value: 0 }, train: {}, holdout: {} },
  catalog: [{ id: 4, rule: { feature: 'pool_quote_gap_bps', op: '<=', value: 0 }, train: {}, holdout: {} }, { id: 7, rule: { feature: 'pool_quote_gap_bps', op: '>', value: 20 }, train: {}, holdout: {} }] };
const dir = mkdtempSync(join(tmpdir(), 'forward-test-')), path = join(dir, 'report.json');
const store = openHarnessStore(':memory:');
try {
  writeFileSync(path, JSON.stringify(report));
  const publicReport = readPublicResearch(path, { now: start });
  store.record([{ ...poolObs({ at: start - 1, mid: 100 }), source: 'robinhood-chain/eth_call' },
    { ...quoteObs({ at: start - 1, mid: 101 }), source: 'robinhood/rhj/prices' }]);
  let state = monitorResearch(store, publicReport, start);
  let second = monitorResearch(store, { ...publicReport, selection: publicReport.catalog[1] }, start);
  assert.equal(state.started_at, start); assert.equal(state.checked, 0, 'discovery data is not forward data');
  state = monitorResearch(store, publicReport, start + 10);
  assert.equal(state.checked, 0); assert.equal(state.last_signal, 'unavailable', 'pre-start observations cannot trigger');
  // The first eligible new data appears at the next sampling time.
  const entry = start + 3610;
  store.record([{ ...poolObs({ at: entry, mid: 100 }), source: 'robinhood-chain/eth_call' },
    { ...quoteObs({ at: entry, mid: 100.5 }), source: 'robinhood/rhj/prices' }]);
  state = monitorResearch(store, publicReport, entry);
  second = monitorResearch(store, { ...publicReport, selection: publicReport.catalog[1] }, entry);
  assert.equal(second.firing, 0, 'each candidate retains independent monitoring');
  assert.equal(state.firing, 1); assert.ok(state.pending); assert.ok(state.gaps > 0, 'collector downtime is recorded');
  const exit = entry + 3600;
  store.record([{ ...poolObs({ at: exit, mid: 101 }), source: 'robinhood-chain/eth_call' },
    { ...quoteObs({ at: exit, mid: 101.5 }), source: 'robinhood/rhj/prices' }]);
  state = monitorResearch(store, publicReport, exit);
  assert.equal(state.closed, 1); assert.ok(state.total_return_pct < 1, 'round trip includes modeled fees and impact');
  state = monitorResearch(store, publicReport, exit);
  assert.equal(state.closed, 1, 'restarting or repeated ticks cannot close twice');
  publishForward(path, [state, second]);
  const view = readPublicResearch(path, { now: exit });
  assert.equal(view.forward.status, 'monitoring'); assert.equal(view.forward.closed, 1);
  assert.equal(view.catalog[1].forward.firing, 0); assert.equal(view.catalog[1].forward.status, 'stale');
  assert.equal(readPublicResearch(path, { now: exit + 301 }).forward.status, 'stale');
  assert.ok(!JSON.stringify(view.forward).includes('qty'), 'public snapshot omits pending trade details');
  const changed = { ...publicReport, selection: { ...publicReport.selection, rule: { ...publicReport.selection.rule, value: 20 } } };
  state = monitorResearch(store, changed, exit + 1);
  assert.equal(state.started_at, exit + 1); assert.equal(state.closed, 0, 'a changed signal starts a new forward record');
  console.log('forward research: publication boundary, paper settlement, restart, gaps and stale status passed');
} finally { store.close(); rmSync(dir, { recursive: true, force: true }); }
