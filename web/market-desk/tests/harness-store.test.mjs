import assert from 'node:assert/strict';
import { openHarnessStore } from '../harness-store.mjs';

const store = openHarnessStore(':memory:');
const o = (observed_at, fetched_at, value, max_age_s = 120) => ({ source: 's', kind: 'quote', key: 'NVDA', observed_at, fetched_at, max_age_s, value });

// Point-in-time: a decision at t=150 must not see a row fetched at t=200, even though it was observed at t=140.
const [a, b] = store.record([o(100, 101, { mid: 1 }), o(140, 200, { mid: 2 })]);
assert.equal(store.asOf('quote', 'NVDA', 150).value.mid, 1, 'rows fetched after the decision time are invisible');
assert.equal(store.asOf('quote', 'NVDA', 250).value.mid, 2, 'once fetched, the later observation wins');
assert.equal(store.asOf('quote', 'NVDA', 99), null, 'nothing known before the first fetch');

// Freshness is judged against observation time at the decision time, not fetch time.
assert.equal(store.asOf('quote', 'NVDA', 150).fresh, true);
assert.equal(store.asOf('quote', 'NVDA', 300).fresh, false, '160 s old against a 120 s limit is stale');
assert.equal(Math.round(store.asOf('quote', 'NVDA', 300).age_s), 160);

// Duplicates of (source, kind, key, observed_at) keep the first copy and return its id.
const [again] = store.record([o(100, 500, { mid: 99 })]);
assert.equal(again, a, 'duplicate observation returns the original id');
assert.equal(store.asOf('quote', 'NVDA', 150).value.mid, 1, 'duplicate did not overwrite the first copy');

// History is ordered and bounded by knowledge time.
assert.deepEqual(store.history('quote', 'NVDA', 250, 0).map(r => r.value.mid), [1, 2]);
assert.deepEqual(store.history('quote', 'NVDA', 150, 0).map(r => r.value.mid), [1]);

// Invalid and future-dated observations are refused atomically.
assert.throws(() => store.record([o(600, 601, { mid: 3 }), { ...o(700, 701, { mid: 4 }), max_age_s: 0 }]), /Invalid observation/);
assert.equal(store.asOf('quote', 'NVDA', 1000).value.mid, 2, 'a failed batch writes nothing');
assert.throws(() => store.record([o(900, 100, { mid: 5 })]), /future/);

// Decision receipts digest the stored input values; a different input set gives a different digest.
const d1 = store.decide({ at: 250, signal: 'x', key: 'NVDA', action: 'buy', status: 'approved', reasons: ['r'], inputs: [a, b] });
const d2 = store.decide({ at: 251, signal: 'x', key: 'NVDA', action: 'buy', status: 'approved', inputs: [a] });
const [r1, r2] = store.decisions(0);
assert.equal(r1.id, d1); assert.deepEqual(r1.inputs, [a, b]); assert.match(r1.input_digest, /^[0-9a-f]{64}$/);
assert.notEqual(r1.input_digest, r2.input_digest); assert.equal(r2.id, d2);

// State and pruning.
store.setState('k', { v: 1 }); assert.deepEqual(store.getState('k'), { v: 1 }); assert.equal(store.getState('missing', 7), 7);
assert.equal(store.prune(['quote'], 120), 1, 'prune removes rows observed before the cutoff');
assert.deepEqual(store.keys('quote', 1000), ['NVDA']);
store.close();
console.log('harness-store ok');
