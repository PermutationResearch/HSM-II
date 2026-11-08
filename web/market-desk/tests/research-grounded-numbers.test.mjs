// Which numbers in a tool result the model may quote ({{value:x}}). At most
// 30 per result, so summary figures must win over long row arrays, and a
// series' first and last points over its middle.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createNumericReferences } from '../research/grounded-numbers.mjs';

// The shape compare_crypto_assets returned in a live turn on 2026-11-07:
// 30 rows of four numbers, then the summary.
const comparison = {
  kind: 'asset_comparison', asset: 'btc', limit: 30,
  rows: Array.from({ length: 30 }, (_, i) => ({ date: `2026-10-${String(i + 1).padStart(2, '0')}`, asset_price: 80000 + i, benchmark_price: 80000 + i, asset_index: 100 + i, benchmark_index: 100 + i })),
  risk: { observations: 30, asset: { cumulative_return_pct: -8.282385494746052, max_drawdown_pct: -10.04046936756997 } },
  coverage: { matched_rows: 30 },
};

const paths = references => references.map(r => r.path);

test('summary figures are quotable even after a long row array', () => {
  const refs = createNumericReferences().add('compare_crypto_assets', comparison);
  assert.ok(paths(refs).includes('risk.asset.cumulative_return_pct'), paths(refs).join());
  assert.ok(paths(refs).includes('risk.asset.max_drawdown_pct'));
  assert.ok(paths(refs).includes('coverage.matched_rows'));
});

test('a series keeps its first and last points', () => {
  const refs = createNumericReferences().add('compare_crypto_assets', comparison);
  assert.ok(paths(refs).includes('rows[0].asset_price'), paths(refs).join());
  assert.ok(paths(refs).includes('rows[29].asset_price'), 'the final price, which the live turn could not quote');
  const long = createNumericReferences().add('t', { values: Array.from({ length: 50 }, (_, i) => i + 0.5) });
  assert.equal(long.length, 20, 'still at most 20 items of one array');
  assert.deepEqual(paths(long).slice(0, 2), ['values[0]', 'values[49]']);
});

test('the bounds stay: 30 references per result, depth 6, identifier keys only', () => {
  const refs = createNumericReferences().add('compare_crypto_assets', comparison);
  assert.equal(refs.length, 30);
  assert.deepEqual(refs.slice(0, 3).map(r => r.token), ['{{value:a}}', '{{value:b}}', '{{value:c}}']);
  const deep = createNumericReferences().add('t', { a: { b: { c: { d: { e: { f: 1.5, g: { h: 2.5 } } } } } }, 'bad-key': 3.5 });
  assert.deepEqual(paths(deep), ['a.b.c.d.e.f']);
});

test('references resolve to their exact values and unknown ones are refused', () => {
  const numbers = createNumericReferences();
  const refs = numbers.add('compare_crypto_assets', comparison);
  const change = refs.find(r => r.path === 'risk.asset.cumulative_return_pct');
  assert.equal(numbers.resolve(`BTC changed ${change.token}% over the window.`), 'BTC changed -8.282385494746052 (compare_crypto_assets: risk.asset.cumulative_return_pct)% over the window.');
  assert.equal(numbers.resolve('BTC changed {{value:zz}}%.'), null);
});

test('review: a token keeps its meaning — no wrong unit, sign, arithmetic or malformed token', () => {
  const numbers = createNumericReferences();
  const refs = numbers.add('t', { price: 0.5, difference_bps: 25 });
  const token = path => refs.find(r => r.path === path).token;
  for (const text of [`Moved ${token('difference_bps')} percent`, `-${token('price')}`, `Net ${token('price')} minus ${token('difference_bps')}`, `${token('price')} + ${token('difference_bps')}`, 'Bad {{ value:a }}', '{{VALUE:a}}'])
    assert.equal(numbers.resolve(text), null, text);
  assert.match(numbers.resolve(`Moved ${token('difference_bps')} bps at ${token('price')}`), /^Moved 25 \(t: difference_bps\) bps at 0\.5 \(t: price\)$/);
});

test('review: a block of bookkeeping fields cannot use up the references', () => {
  const meta = Object.fromEntries(Array.from({ length: 40 }, (_, i) => [`m${i}`, i]));
  const refs = createNumericReferences().add('t', { meta, quotes: [{ px: 123.45 }, { px: 130.1 }] });
  assert.deepEqual(refs.filter(r => /px/.test(r.path)).map(r => r.path), ['quotes[0].px', 'quotes[1].px']);
  assert.equal(refs.length, 30);
});
