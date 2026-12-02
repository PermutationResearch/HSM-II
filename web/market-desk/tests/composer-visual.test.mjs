import test from 'node:test';
import assert from 'node:assert/strict';
import { composerVisual } from '../research/composer-visual.mjs';

const evidence = payload => ({ id: 'ev_1111111111111111', tool: 'get_series', created_at: 100, payload });

test('series chart data contains every retained point independently of a model digest', () => {
  const rows = Array.from({ length: 100 }, (_, time) => ({ time, close: time + 10 }));
  const result = composerVisual(evidence({ kind: 'price_series', symbol: 'BTC-USD', source: 'Coinbase', observed_at: 99, rows }));
  assert.equal(result.kind, 'series'); assert.equal(result.unit, 'USD'); assert.equal(result.source, 'Coinbase');
  assert.equal(result.series[0].rows.length, 100);
  assert.deepEqual(result.series[0].rows[23], { time: 23, value: 33 });
  assert.equal(result.evidence_id, 'ev_1111111111111111'); assert.equal(result.observed_at, 99);
  assert.deepEqual(Object.fromEntries(['input_rows', 'valid_rows', 'shown_rows', 'excluded_invalid', 'explicit_gaps', 'sampled', 'sampling', 'excluded_by_limit', 'from', 'to'].map(key => [key, result.coverage[key]])), { input_rows: 100, valid_rows: 100, shown_rows: 100, excluded_invalid: 0,
    explicit_gaps: 0, sampled: false, sampling: 'none', excluded_by_limit: 0, from: 0, to: 99 });
});

test('explicit gaps and zero prices are preserved without synthetic connecting values', () => {
  const result = composerVisual(evidence({ unit: 'USD', rows: [{ time: 1, value: 2 }, { time: 2, value: null },
    { time: 3, value: 0 }, { time: 'bad', value: 4 }, { time: 4, value: 5 }] }));
  assert.deepEqual(result.series[0].rows, [{ time: 1, value: 2 }, { time: 2, value: null }, { time: 3, value: 0 }, { time: 4, value: 5 }]);
  assert.equal(result.coverage.explicit_gaps, 1); assert.equal(result.coverage.excluded_invalid, 1);
});

test('bounded series keep genuine endpoints and a source break with explicit sampling coverage', () => {
  const rows = Array.from({ length: 50 }, (_, time) => ({ time, close: time === 25 ? null : time * 2 }));
  const result = composerVisual(evidence({ rows }), { maxRows: 10 });
  const shown = result.series[0].rows;
  assert.ok(shown.length <= 10); assert.deepEqual(shown[0], { time: 0, value: 0 });
  assert.deepEqual(shown.at(-1), { time: 49, value: 98 });
  assert.ok(shown.some(row => row.time === 25 && row.value === null));
  for (const row of shown) assert.equal(row.value, rows[row.time].close, 'every plotted value comes from the exact source row');
  assert.equal(result.coverage.sampled, true); assert.equal(result.coverage.excluded_by_limit, 50 - shown.length);
});

test('a highly fragmented source uses a contiguous bounded tail rather than dropping internal breaks', () => {
  const rows = Array.from({ length: 40 }, (_, time) => ({ time, value: time % 2 ? null : time }));
  const result = composerVisual(evidence({ rows }), { maxRows: 8 });
  assert.equal(result.coverage.sampling, 'tail');
  assert.deepEqual(result.series[0].rows, rows.slice(-8));
});

test('funding charts scale actual hourly fractions into interval percent and distinguish annualized mean', () => {
  const result = composerVisual(evidence({ kind: 'perp_funding', venue: 'hyperliquid', symbol: 'HYPE',
    source: 'Hyperliquid funding history', current: { time: 3, rate: -0.00001 }, mean_annualized: 0.0876,
    history: [{ time: 1, rate: 0.00002 }, { time: 2, rate: 0 }, { time: 3, rate: -0.00001 }], note: 'Positive: longs pay shorts.' }));
  assert.equal(result.kind, 'funding'); assert.equal(result.unit, '%'); assert.match(result.title, /per 1h/);
  assert.deepEqual(result.series[0].rows, [{ time: 1, value: 0.002 }, { time: 2, value: 0 }, { time: 3, value: -0.001 }]);
  assert.equal(result.summary[0].value, -0.001); assert.equal(result.summary[0].suffix, 'per 1h');
  assert.equal(result.summary[1].value, 8.76); assert.match(result.summary[1].suffix, /per year.*no compounding/);
  assert.deepEqual(result.notes, ['Positive: longs pay shorts.']);
});

test('Backpack funding uses the source interval and does not invent an hourly basis', () => {
  const payload = { kind: 'perp_funding', venue: 'backpack', interval_hours: 8, symbol: 'BTC_USDC_PERP',
    history: [{ time: 1, rate: 0.0001 }, { time: 2, rate: 0.0002 }] };
  assert.match(composerVisual(evidence(payload)).series[0].label, /per 8h/);
  assert.match(composerVisual(evidence({ ...payload, interval_hours: null })).title, /duration unavailable/);
});

test('prediction histories show contract cents with a fixed range and preserve unavailable periods', () => {
  const result = composerVisual(evidence({ kind: 'kalshi_history', ticker: 'KXFED-26DEC', title: 'Fed decision',
    outcome: 'Yes', rows: [{ time: 1, price: 0 }, { time: 2, price: null }, { time: 3, price: 0.6 }, { time: 4, price: 1.1 }] }));
  assert.equal(result.kind, 'prediction'); assert.equal(result.unit, '¢'); assert.deepEqual(result.bounds, [0, 100]);
  assert.equal(result.title, 'Fed decision'); assert.equal(result.series[0].label, 'Yes');
  assert.deepEqual(result.series[0].rows, [{ time: 1, value: 0 }, { time: 2, value: null }, { time: 3, value: 60 }, { time: 4, value: null }]);
});

test('the existing hover-line receipt shape without kind still uses its exact market-history tool unit', () => {
  const record = { id: 'ev_1111111111111111', tool: 'get_polymarket_price_history', created_at: 100,
    args: { token_id: '12345', interval: '1w' }, payload: { token_id: '12345', source: 'Polymarket CLOB price history',
      interval: '1w', observed_at: 100, rows: [{ time: 10, price: 0.086 }, { time: 20, price: 0.091 }] } };
  const result = composerVisual(record);
  assert.equal(result.kind, 'prediction'); assert.equal(result.unit, '¢'); assert.deepEqual(result.bounds, [0, 100]);
  assert.deepEqual(result.series[0].rows, [{ time: 10, value: 8.6 }, { time: 20, value: 9.1 }]);
});

test('category comparisons require explicit label/value rows and a shared declared unit', () => {
  const rows = [{ label: 'Observed strategy', value: 2.3 }, { label: 'Observed benchmark', value: -0.5 }];
  assert.equal(composerVisual(evidence({ rows })).categories, undefined);
  const result = composerVisual(evidence({ rows, unit: '%', title: 'Recorded returns' }));
  assert.equal(result.kind, 'comparison'); assert.equal(result.title, 'Recorded returns');
  assert.deepEqual(result.categories.map(row => [row.label, row.value]), [['Observed strategy', 2.3], ['Observed benchmark', -0.5]]);
});

test('a digest, a quote snapshot, or one numeric point cannot become an invented history', () => {
  for (const payload of [{ rows: { count: 50, first: [{ time: 1, value: 1 }], last: { time: 50, value: 50 } } },
    { price: 0.6, observed_at: 10 }, { rows: [{ time: 1, close: 10 }] }]) assert.equal(composerVisual(evidence(payload)).series, undefined);
});
