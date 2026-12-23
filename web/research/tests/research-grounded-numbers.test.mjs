// Which numbers in a tool result the model may quote ({{value:x}}). At most
// 30 per result, so summary figures must win over long row arrays, and a
// series' first and last points over its middle.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createNumericReferences } from '../core/grounded-numbers.mjs';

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

// The cap was 30 until 2026-11-08; it is 48 so a ranked list carries both its volumes and its prices.
test('the bounds stay: 48 references per result, depth 6, identifier keys only', () => {
  const refs = createNumericReferences().add('compare_crypto_assets', comparison);
  assert.equal(refs.length, Math.min(48, refs.length), 'never more than 48');
  assert.ok(refs.length <= 48);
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
  const meta = Object.fromEntries(Array.from({ length: 60 }, (_, i) => [`m${i}`, i]));
  const refs = createNumericReferences().add('t', { meta, quotes: [{ px: 123.45 }, { px: 130.1 }] });
  assert.deepEqual(refs.filter(r => /px/.test(r.path)).map(r => r.path), ['quotes[0].px', 'quotes[1].px']);
  assert.equal(refs.length, 48);
});

test('ranked lists: every volume gets a token, and timestamps, ages, counts and ranks wait behind the figures', () => {
  const events = venue => Array.from({ length: 10 }, (_, i) => ({ rank: i + 1, volume_24h: 1e6 - i * 1e4, liquidity: 5e5 + i, markets: 3 + i, lead: { price: 0.5 + i / 100, volume_24h: 1e5 + i } }));
  const payload = { observed_at: 1794171134, polymarket: { observed_at: 1794171095, events: events() }, kalshi: { observed_at: 1794171094, age_seconds: 40, scanned_markets: 182775, events: events() } };
  const refs = createNumericReferences().add('top_prediction_markets', payload), got = new Set(paths(refs));
  for (const v of ['polymarket', 'kalshi']) for (let i = 0; i < 10; i++) assert.ok(got.has(`${v}.events[${i}].volume_24h`), `${v} event ${i} volume has a token`);
  for (let i = 0; i < 10; i++) assert.ok(got.has(`polymarket.events[${i}].lead.price`), `polymarket event ${i} price has a token`);
  for (const p of ['observed_at', 'kalshi.age_seconds', 'kalshi.scanned_markets', 'polymarket.events[0].rank']) assert.ok(!got.has(p), `${p} does not take a token ahead of the figures`);
});

// Live sizing answer, 2026-11-17 ("portfolio $20,000; maximum planned loss 1%; entry $50; stop 8% below"): run_code
// returned every operand and result, yet the rows that showed the formula were removed as arithmetic. A formula that
// states its result is redone in code from the cited values: it stands when it holds and is refused when it does not.
test('a formula between references is recomputed: it stands when it holds and is refused when it does not', () => {
  const numbers = createNumericReferences();
  const refs = numbers.add('run_code', { result: { portfolio: 20000, riskPercent: 1, riskBudget: 200, entry: 50, stopPercent: 8, riskPerShare: 4, stopPrice: 46, wholeShares: 50, positionNotional: 2500, allocationPercent: 12.5 } });
  const t = name => refs.find(r => r.path === `result.${name}`).token;
  assert.equal(numbers.resolve(`| Dollar risk budget | $${t('portfolio')} × ${t('riskPercent')}% = **$${t('riskBudget')}** |`),
    '| Dollar risk budget | $20000 (run_code: result.portfolio) × 1 (run_code: result.riskPercent)% = **$200 (run_code: result.riskBudget)** |', 'a percent operand is a hundredth');
  assert.notEqual(numbers.resolve(`floor($${t('riskBudget')} ÷ $${t('riskPerShare')}) = **${t('wholeShares')} shares**`), null, 'a rounded-down quotient');
  assert.notEqual(numbers.resolve(`$${t('positionNotional')} ÷ $${t('portfolio')} = ${t('allocationPercent')}%`), null, 'a percent result is a hundredth');
  assert.notEqual(numbers.resolve(`$${t('entry')} − $${t('entry')} × ${t('stopPercent')}% = $${t('stopPrice')}`), null, 'multiplication binds before subtraction');
  assert.equal(numbers.resolve(`$${t('entry')} − $${t('riskPerShare')} = $${t('wholeShares')}`), null, 'a formula that does not hold is refused, dollar signs or not');
  assert.equal(numbers.resolve(`${t('portfolio')} × ${t('riskPercent')}% = ${t('riskPerShare')}`), null, 'a wrong product is refused');
});
