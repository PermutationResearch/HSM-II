// Axis scales (2026-11-21). The owner's "Most traded prediction markets: price vs liquidity" scatter drew y ticks
// 67,756,786 · 49,563,304 · … · -5,017,141 (a negative tick for liquidity), only the x ends 0.0015 and 0.963, and no axis
// names or units. Fixture values match that card: liquidity from $1,750 to $62,737,895, lead prices 0.0015 to 0.963.
import test from 'node:test';
import assert from 'node:assert/strict';
import { niceTicks, tickLabels, formatValue, axisFor, fieldLabel, shortLabel } from '../core/json-runtime/axis-scale.mjs';

test('the owner\'s liquidity axis takes round ticks from zero, none negative, labelled in compact dollars', () => {
  const y = niceTicks(1750, 62737895);
  assert.deepEqual(y.ticks, [0, 20e6, 40e6, 60e6, 80e6]);
  assert.deepEqual(tickLabels(y.ticks, y.step, 'usd'), ['$0', '$20M', '$40M', '$60M', '$80M']);
});

test('the owner\'s price axis has ticks between its ends and reads a 0–1 price as a percentage', () => {
  const x = niceTicks(0.0015, 0.963);
  assert.deepEqual(x.ticks, [0, 0.2, 0.4, 0.6, 0.8, 1]);
  assert.deepEqual(tickLabels(x.ticks, x.step, 'probability'), ['0%', '20%', '40%', '60%', '80%', '100%']);
});

test('ticks step by 1, 2 or 5, cover the data, never go below zero for nonnegative data, and number 4 to 6', () => {
  let seed = 7; const rnd = () => (seed = (seed * 16807) % 2147483647) / 2147483647;
  for (let k = 0; k < 20000; k++) {
    const e = Math.floor(rnd() * 12) - 6, lo = rnd() * 10 ** e, hi = lo + rnd() * 10 ** (e + rnd() * 3) + 10 ** (e - 3), t = niceTicks(lo, hi);
    const mantissa = t.step / 10 ** Math.floor(Math.log10(t.step) + 1e-9);
    assert.ok([1, 2, 5].some(m => Math.abs(mantissa - m) < 1e-6), `1-2-5 step for ${lo}..${hi}: ${t.step}`);
    assert.ok(t.ticks.length >= 4 && t.ticks.length <= 6, `4–6 ticks for ${lo}..${hi}: ${t.ticks}`);
    assert.ok(t.lo >= 0 && t.lo <= lo && t.hi >= hi, `covers ${lo}..${hi} from zero or above: ${t.ticks}`);
  }
  assert.deepEqual(niceTicks(950, 1010).ticks, [940, 960, 980, 1000, 1020], 'zero far from the data is not forced in');
  assert.deepEqual(niceTicks(-0.5, 0.8).ticks, [-0.5, 0, 0.5, 1], 'a measure with negatives keeps them');
  assert.deepEqual(niceTicks(5, 5).ticks, [4.5, 5, 5.5], 'one value still gets an axis');
  assert.equal(niceTicks(NaN, 1), null);
});

test('labels share one compact unit per axis and only the decimals the step needs', () => {
  assert.deepEqual(tickLabels([0, 500000, 1000000, 1500000], 500000, 'number'), ['0', '0.5M', '1M', '1.5M']);
  assert.deepEqual(tickLabels([0, 5000, 10000, 15000], 5000, 'number'), ['0', '5k', '10k', '15k']);
  assert.deepEqual(tickLabels([0, 2000, 4000], 2000, 'usd'), ['$0', '$2,000', '$4,000'], 'under 10k stays whole');
  assert.deepEqual(tickLabels([-0.5, 0, 0.5, 1], 0.5, 'percent'), ['-0.5%', '0%', '0.5%', '1%']);
  assert.deepEqual(tickLabels([0, 0.05, 0.1], 0.05, 'probability'), ['0%', '5%', '10%']);
  assert.deepEqual(tickLabels([2e9, 4e9], 2e9, 'usd'), ['$2B', '$4B']);
});

test('inspection shows a value in full in its unit', () => {
  assert.equal(formatValue(0.4123, 'probability'), '41.23%');
  assert.equal(formatValue(3400000, 'usd'), '$3,400,000');
  assert.equal(formatValue(-4.2, 'percent'), '-4.2%');
  assert.equal(formatValue(1234.5678, 'number'), '1,234.5678');
});

test('an axis is named after its column, with the unit its name and values say', () => {
  const outcomes = [{ title: 'A', lead: { outcome: 'Yes', price: 0.4 } }];
  assert.deepEqual(axisFor('lead.price', [0.0015, 0.963], outcomes), { label: 'Lead price', format: 'probability' });
  assert.deepEqual(axisFor('liquidity', [1750, 62737895]), { label: 'Liquidity', format: 'usd' });
  assert.deepEqual(axisFor('price', [0.4, 0.9], [{ symbol: 'PENNY', price: 0.4 }]), { label: 'Price', format: 'number' }, 'a penny stock is not a probability');
  assert.deepEqual(axisFor('midpoint', [0.4, 0.6], [{ ticker: 'K', outcome: 'Yes', midpoint: 0.4 }]), { label: 'Midpoint', format: 'probability' });
  assert.deepEqual(axisFor('expected_return_pct', [4.2, -0.6]), { label: 'Expected return %', format: 'percent' });
  assert.deepEqual(axisFor('volume_usd', [1, 2]), { label: 'Volume USD', format: 'usd' });
  assert.deepEqual(axisFor('x', [1, 2]), { format: 'number' }, 'a bare x names nothing');
  assert.equal(fieldLabel('values.TxCnt'), 'Values Tx Cnt');
});

test('a point name is short and cut at a word', () => {
  assert.equal(shortLabel('Super Bowl LXI winner'), 'Super Bowl LXI winner');
  assert.equal(shortLabel('Will the Fed cut rates in December 2026?'), 'Will the Fed cut rates…');
  assert.equal(shortLabel('Supercalifragilisticexpialidocious market'), 'Supercalifragilisticexp…');
});
