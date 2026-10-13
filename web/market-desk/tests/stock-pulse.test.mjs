import assert from 'node:assert/strict';
import { createStockPulse, PULSE_ACTIVITIES } from '../stock-pulse.mjs';
const token = '0x' + '1'.repeat(40), other = '0x' + '2'.repeat(40), wallet = '0x' + '3'.repeat(40), wallet2 = '0x' + '4'.repeat(40);
const tx = (n) => '0x' + n.toString(16).padStart(64, '0');
let clock = 10_000;
const row = (id, over = {}) => ({ id, token, symbol: 'AAPL', ts: clock - 10, tx: tx(1), activity: 'received', activity_evidence: 'receipt-transfer', usd: 10, recipient_count: 3, wallet, origin: 'rhtrenches-public', ...over });
const pulse = createStockPulse({ now: () => clock, bucketSeconds: 60, maxAgeSeconds: 3600, maxRows: 4 });
pulse.ingestTape([row('a'), row('a'), row('b', { activity: 'unknown', activity_evidence: 'unavailable', usd: null, tx: tx(2) })]);
let v = pulse.view();
assert.equal(v.totals.events, 2, 'rows deduplicate by id');
assert.equal(v.totals.counts.received, 1); assert.equal(v.totals.counts.other, 1); assert.equal(v.totals.unpriced, 1);
assert.equal(v.totals.usd_known, 10);
pulse.ingestTape([row('b', { ts: clock - 5, activity: 'claimed', activity_evidence: 'receipt-claim', usd: 4, recipient_count: 58, tx: tx(2) })]);
v = pulse.view();
assert.equal(v.totals.counts.other, 0); assert.equal(v.totals.counts.claimed, 1, 'receipt evidence upgrades a row in place');
assert.equal(v.totals.batches, 2); assert.equal(v.totals.mechanisms.claim, 1); assert.equal(v.totals.mechanisms.transfer, 1);
assert.deepEqual(Object.keys(v.totals.counts), PULSE_ACTIVITIES);
// buckets by floor(ts / bucket)
pulse.ingestTape([row('c', { ts: clock - 130, activity: 'airdrop', activity_evidence: 'receipt-fanout', tx: tx(3), wallet: wallet2 })]);
v = pulse.view();
assert.equal(v.activity.length, 2, 'two minute buckets'); assert.equal(v.activity[0].counts.airdrop, 1); assert.equal(v.activity[0].ts % 60, 0);
assert.equal(v.totals.wallets, 2);
assert.equal(pulse.view(clock, { maxAgeSeconds: 60 }).totals.events, 2, 'a narrower view window hides older rows without pruning them');
assert.equal(pulse.view(clock, { maxAgeSeconds: 60 }).window.window_seconds, 60);
assert.equal(pulse.view(clock, { maxAgeSeconds: 999999 }).window.window_seconds, 3600, 'the view window never exceeds retention');
assert.equal(v.stocks[0].symbol, 'AAPL'); assert.equal(v.stocks[0].events, 3); assert.equal(v.stocks[0].wallets, 2); assert.equal(v.stocks[0].usd_estimate, 24);
assert.equal(v.batches[0].tx, tx(2), 'batches newest first'); assert.equal(v.batches.find(b => b.tx === tx(2)).recipient_count, 58);
// a batch takes its strongest row evidence; swap rows fold into "swap"
pulse.ingestTape([row('d', { activity: 'buy', activity_evidence: 'verified-swap', tx: tx(1), token: other, symbol: 'MSFT', origin: 'live-rpc' })]);
v = pulse.view();
assert.equal(v.batches.find(b => b.tx === tx(1)).mechanism, 'swap'); assert.equal(v.totals.counts.swap, 1);
assert.deepEqual(v.batches.find(b => b.tx === tx(1)).stocks, ['AAPL', 'MSFT']);
assert.equal(v.flows.find(f => f.mechanism === 'swap').symbol, 'MSFT');
// cap and age retention
pulse.ingestTape([row('e', { tx: tx(5) }), row('f', { tx: tx(6) })]);
assert.equal(pulse.view().totals.events, 4, 'row cap drops the oldest rows');
clock += 3700; pulse.ingestTape([]);
assert.equal(pulse.view().totals.events, 0, 'age window prunes everything older than max age');
// rejects malformed rows and future timestamps
pulse.ingestTape([row('g', { ts: clock + 120 }), row('h', { token: 'nope' }), { id: 'i' }, null]);
assert.equal(pulse.view().totals.events, 0);
// quotes: monotonic ring per token, bounded, movers sorted
const q = createStockPulse({ now: () => clock, quotePoints: 3 });
q.ingestQuotes([{ token, symbol: 'AAPL', mid: 100, generated_at: clock - 40 }, { token, symbol: 'AAPL', mid: 100, generated_at: clock - 40 }, { token, symbol: 'AAPL', mid: 110, generated_at: clock - 20 }]);
q.ingestQuotes([{ token: other, symbol: 'MSFT', mid: 50, generated_at: clock - 40 }, { token: other, symbol: 'MSFT', mid: 45, generated_at: clock - 20 }, { token: '0x' + '5'.repeat(40), symbol: 'X', mid: 0, generated_at: clock }, { token: '0x' + '6'.repeat(40), symbol: 'Y', mid: 1, generated_at: clock + 500 }]);
v = q.view();
assert.equal(v.quotes.tracked, 2); assert.equal(v.quotes.gainers[0].symbol, 'AAPL'); assert.equal(Math.round(v.quotes.gainers[0].change_pct), 10);
assert.equal(v.quotes.losers[0].symbol, 'MSFT'); assert.equal(v.quotes.gainers.length, 1, 'gainers hold only positive changes');
assert.equal(v.quotes.losers.length, 1, 'losers hold only negative changes'); assert.equal(Math.round(v.quotes.losers[0].change_pct), -10);
assert.equal(v.quotes.gainers[0].points, 2, 'duplicate generated_at is ignored');
q.ingestQuotes([{ token, symbol: 'AAPL', mid: 120, generated_at: clock - 10 }, { token, symbol: 'AAPL', mid: 130, generated_at: clock - 5 }]);
assert.equal(q.view().quotes.gainers[0].points, 3, 'quote ring is bounded');
assert.equal(q.view().quotes.gainers[0].series[0][1], 110, 'oldest point dropped first');
assert.match(v.note, /never verified spending/);
assert.deepEqual(q.quoteSeries(token.toUpperCase()).map(p => p[1]), [110, 120, 130], 'quoteSeries returns the ring, case-insensitive');
assert.deepEqual(q.quoteSeries('0x' + '9'.repeat(40)), []);
const acts = createStockPulse({ now: () => clock }); acts.ingestTape([row('x', { ts: clock - 100 }), row('y', { ts: clock - 5000, tx: tx(9) }), row('z', { token: other, ts: clock - 50, tx: tx(8) })]);
assert.equal(acts.activityCount(token, 3600), 1, 'activityCount is per token and window'); assert.equal(acts.activityCount(token, 7200), 2); assert.equal(acts.activityCount(other, 3600), 1);
// a swap leg seen through both the reference feed and the local indexer counts once, preferring the local row
{
  const local = (n, over = {}) => row(`${tx(50)}:${n}:${token}:buy`, { origin: 'live-rpc', tx: tx(50), activity: 'buy', activity_evidence: 'verified-swap', ...over });
  const reference = (over = {}) => row('rhtrenches:777', { origin: 'rhtrenches-public', tx: tx(50), activity: 'unknown', activity_evidence: 'unavailable', ...over });
  const after = createStockPulse({ now: () => clock, maxAgeSeconds: 3600 }), before = createStockPulse({ now: () => clock, maxAgeSeconds: 3600 });
  after.ingestTape([reference(), local(3)]);   // local arrives second and supersedes the reference row
  before.ingestTape([local(3), reference()]);  // reference arrives second and is dropped
  for (const [name, pulse] of [['reference first', after], ['local first', before]]) {
    const view = pulse.view();
    assert.equal(view.totals.events, 1, `${name}: one swap leg is one event`);
    assert.equal(view.totals.counts.swap, 1, `${name}: the surviving row is the local verified swap`);
    assert.equal(pulse.size().rows, 1);
  }
  before.ingestTape([local(3), local(3, { origin: 'other' })]);
  assert.equal(before.view().totals.events, 1, 'the same tx:logIndex id is one row whatever origin reports it');
  before.ingestTape([local(4)]);
  assert.equal(before.view().totals.events, 2, 'a second log in the same transaction is a different leg');
  before.ingestTape([reference({ id: 'rhtrenches:778', token: other, symbol: 'MSFT' })]);
  assert.equal(before.view().totals.events, 3, 'a reference row for a different token in that transaction is not a duplicate');
}
console.log('stock pulse: dedup and in-place upgrade, buckets, stocks, batches, flows, retention, quote ring and movers passed');
