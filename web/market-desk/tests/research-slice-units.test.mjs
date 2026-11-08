// Decimal arithmetic, snapshots and the calculation: the parts that must be exact.
import test from 'node:test';
import assert from 'node:assert/strict';
import { add, sub, mul, div, round, compare } from '../research/decimal.mjs';
import { canonicalJson, createSnapshot, snapshotIntact } from '../research/evidence-snapshot.mjs';
import { calculateVenueCompare, CALC_VERSION, MAX_OBSERVATION_SKEW_MS } from '../research/venue-compare-calc.mjs';

test('decimal arithmetic is exact where floats are not', () => {
  assert.equal(add('0.1', '0.2'), '0.3');
  assert.equal(sub('1.10', '1'), '0.10');
  assert.equal(mul('1.1', '1.1'), '1.21');
  assert.equal(add('12345678901234567890.1', '0.2'), '12345678901234567890.3');
  assert.equal(sub('1', '3'), '-2');
});

test('division and rounding send exact ties to the even neighbour', () => {
  assert.equal(div('1', '8', 2), '0.12', '0.125 rounds down to even');
  assert.equal(div('3', '8', 2), '0.38', '0.375 rounds up to even');
  assert.equal(div('-1', '8', 2), '-0.12', 'negative ties too');
  assert.equal(div('1', '3', 4), '0.3333');
  assert.equal(round('2.5', 0), '2');
  assert.equal(round('3.5', 0), '4');
  assert.equal(round('1.5', 3), '1.500');
});

test('decimal refuses anything but plain decimal strings', () => {
  assert.throws(() => add(0.1, '0.2'), TypeError, 'a float has already lost the exact value');
  assert.throws(() => add('1e5', '1'), RangeError, 'exponents are not plain decimals');
  assert.throws(() => add('NaN', '1'), RangeError);
  assert.throws(() => add('', '1'), RangeError);
  assert.throws(() => div('1', '0', 2), RangeError);
  assert.equal(compare('1.50', '1.5'), 0, 'scale does not change equality');
});

const snapshot = (overrides = {}) => createSnapshot({
  source_id: 'test-source', source_url: 'https://example.test/x', observed_at_ms: 1000, units: { price: 'USD' }, fields: { a: '1' }, coverage: { n: 1 }, ...overrides,
});

test('a snapshot id follows its content and ignores key order', () => {
  assert.equal(snapshot({ fields: { a: '1', b: '2' } }).id, snapshot({ fields: { b: '2', a: '1' } }).id);
  assert.notEqual(snapshot({ fields: { a: '1' } }).id, snapshot({ fields: { a: '2' } }).id);
  assert.equal(canonicalJson({ b: 1, a: [true, null] }), '{"a":[true,null],"b":1}');
  assert.throws(() => canonicalJson({ a: NaN }), TypeError);
});

test('a snapshot is frozen and detects tampering', () => {
  const original = snapshot();
  assert.ok(snapshotIntact(original));
  assert.throws(() => { original.fields.a = '9'; }, TypeError, 'nested fields are frozen');
  const tampered = { ...structuredClone(original), fields: { a: '9' } };
  assert.equal(snapshotIntact(tampered), false);
});

test('a snapshot must carry its provenance, and an empty one must say why', () => {
  assert.throws(() => snapshot({ source_id: '' }), TypeError);
  assert.throws(() => snapshot({ source_url: 'http://example.test' }), TypeError);
  assert.throws(() => snapshot({ observed_at_ms: 0 }), TypeError);
  assert.throws(() => snapshot({ units: null }), TypeError);
  assert.throws(() => snapshot({ fields: null }), TypeError);
  assert.equal(snapshot({ fields: null, errors: ['HTTP 500'] }).fields, null);
});

const inputs = ({ bids = [['75698.5', '1'], ['75698.6', '2']], asks = [['75699.3', '1'], ['75699.2', '2']], midPx = '75773.5', backpackAt = 1000, hyperliquidAt = 1000 } = {}) => ({
  backpack: snapshot({ fields: { bids, asks }, observed_at_ms: backpackAt }),
  hyperliquid: snapshot({ fields: { midPx }, observed_at_ms: hyperliquidAt }),
  polymarket: snapshot({ fields: { markets: [{ question: 'Q', outcomes: [{ label: 'Yes', price: '0.455' }, { label: 'No', price: 0.545 }] }] } }),
});

test('the calculation finds the best prices by value and matches a hand-checked answer', () => {
  const result = calculateVenueCompare(inputs());
  assert.equal(result.calc_version, CALC_VERSION);
  assert.equal(result.backpack.best_bid, '75698.6', 'Backpack lists bids ascending, so position is wrong');
  assert.equal(result.backpack.best_ask, '75699.2');
  assert.equal(result.backpack.mid, '75698.90000000');
  // (75699.2 - 75698.6) * 10000 / 75698.9 = 0.07926...
  assert.equal(result.backpack.spread_bps, '0.0793');
  assert.equal(result.basis.backpack_minus_hyperliquid, '-74.60000000');
  // -74.6 * 10000 / 75773.5 = -9.8451...
  assert.equal(result.basis.bps_of_hyperliquid, '-9.8451');
  assert.equal(result.basis.comparable, true);
  // v2: the fixture's Polymarket market has a float outcome price, so it is dropped with a reason;
  // nothing about the two venues is refused.
  assert.deepEqual(result.reasons.filter(r => !/^Polymarket/.test(r)), []);
});

test('the same snapshots give the same bytes', () => {
  assert.equal(canonicalJson(calculateVenueCompare(inputs())), canonicalJson(calculateVenueCompare(inputs())));
});

test('a float price from a provider is never calculated, and is refused out loud', () => {
  const { polymarket, reasons } = calculateVenueCompare(inputs());
  assert.deepEqual(polymarket.markets, [], 'v2 drops a market with a float outcome price instead of shrinking it');
  assert.ok(reasons.some(r => /Polymarket market dropped: missing or invalid outcome prices/.test(r)), reasons.join());
  const floatBook = calculateVenueCompare(inputs({ bids: [[75698.6, 1]] }));
  assert.equal(floatBook.backpack.mid, null);
  assert.equal(floatBook.basis.comparable, false);
  assert.ok(floatBook.reasons.some(r => /level\(s\) that do not parse/.test(r)), floatBook.reasons.join());
});

test('a crossed book yields no midpoint or comparison, and says so', () => {
  const result = calculateVenueCompare(inputs({ bids: [['75700', '1']], asks: [['75699', '1']] }));
  assert.equal(result.backpack.mid, null);
  assert.equal(result.basis.bps_of_hyperliquid, null);
  assert.match(result.reasons.join(), /crossed/);
});

test('observations too far apart are not compared', () => {
  const atLimit = calculateVenueCompare(inputs({ hyperliquidAt: 1000 + MAX_OBSERVATION_SKEW_MS }));
  assert.equal(atLimit.basis.comparable, true);
  const beyond = calculateVenueCompare(inputs({ hyperliquidAt: 1001 + MAX_OBSERVATION_SKEW_MS }));
  assert.equal(beyond.basis.comparable, false);
  assert.equal(beyond.backpack.mid, '75698.90000000', 'each venue figure survives on its own');
  assert.match(beyond.reasons.join(), /apart/);
});

test('a failed source leaves the others and explains the gap', () => {
  const { backpack, polymarket } = inputs();
  const hyperliquid = snapshot({ fields: null, errors: ['HTTP 500'] });
  const result = calculateVenueCompare({ backpack, hyperliquid, polymarket });
  assert.equal(result.backpack.mid, '75698.90000000');
  assert.equal(result.hyperliquid.mid, null);
  assert.equal(result.basis.comparable, false);
  assert.match(result.reasons.join(), /Hyperliquid/);
});
