import assert from 'node:assert/strict';
import { summarizeLiveActivity } from '../live-activity.mjs';

const nowSeconds = 1000;
const make = (id, patch = {}) => ({ id, tx: id, ts: 990, origin: 'live-rpc', side: 'buy', usd: 10, pool_verified: true, canonicality: 'unconfirmed', ...patch });
const recent = make('recent');
const report = summarizeLiveActivity([recent, { ...recent }, make('unpriced', { side: 'sell', usd: null, pool_verified: false }), make('safe', { canonicality: 'safe', usd: 20 })], { nowSeconds });
assert.equal(report.swaps, 3, 'Unconfirmed live swaps contribute activity before safe-head accounting catches up');
assert.equal(report.buys, 2);
assert.equal(report.sells, 1);
assert.equal(report.known_volume_usd, 30);
assert.equal(report.volume_usd, null, 'Unpriced activity must not masquerade as a complete USD total');
assert.equal(report.unpriced_swaps, 1);
assert.equal(report.priced_swaps, 2);
assert.equal(report.provisional_swaps, 1, 'Provisional event matches must be counted separately from authenticated pools');
assert.equal(report.verified_pool_swaps, 2);
assert.equal(report.window_complete, false, 'A short retained tape cannot prove complete five-minute coverage');
assert.equal(report.window_seconds, 300);
assert.equal(report.transactions, 3);

const excluded = summarizeLiveActivity([make('fixture', { origin: 'fixture' }), make('old', { ts: 699 }), make('future', { ts: 1001 }), make('removed', { removed: true }), make('orphan', { canonicality: 'orphaned' }), make('invalid', { ts: null })], { nowSeconds });
assert.equal(excluded.swaps, 0, 'Fixtures, other windows and orphaned observations cannot inflate live activity');
assert.equal(excluded.oldest_ts, null);
assert.equal(excluded.volume_usd, null, 'An empty observed window has no measured dollar volume');

const route = summarizeLiveActivity([make('route:0', { tx: 'route', ts: 700 }), make('route:1', { tx: 'route', ts: 1000, usd: 15 })], { nowSeconds, retainedLimit: 2 });
assert.equal(route.swaps, 2, 'Distinct swap legs within one route remain distinct observations');
assert.equal(route.transactions, 1, 'Transaction count does not double count routed swaps');
assert.equal(route.volume_usd, 25);
assert.equal(route.buffer_at_limit, true);
assert.equal(route.observed_span_seconds, 300);
assert.equal(route.window_complete, false, 'Even a full buffer span does not prove complete chain coverage');
assert.equal(summarizeLiveActivity([make('bad-price', { usd: -1 })], { nowSeconds }).unpriced_swaps, 1);
assert.throws(() => summarizeLiveActivity([], { nowSeconds: NaN }), /nowSeconds/);
assert.throws(() => summarizeLiveActivity([], { nowSeconds, windowSeconds: 0 }), /windowSeconds/);
console.log('live activity: unconfirmed swaps, independent accounting scope, retained-window limits, known USD subtotal, route counts and exclusions passed');
