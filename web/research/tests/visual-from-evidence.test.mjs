// visualize_data draws an evidence handle's rows in the shape they have (owner, 2026-11-10). The model names the
// handle, optionally the path, measure and columns; it never picks a kind or re-types rows. Fixtures keep the field
// layouts of real stored results (price series, a THELMA-style ranking, a Pinechart-style threshold study, funding
// history) with made-up values.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createVisualTool, validateVisual } from '../core/json-runtime/visual-catalog.mjs';
import { shapeOf, shapeRecords } from '../core/json-runtime/shape-visual.mjs';

const day = Date.parse('2026-08-01T00:00:00Z') / 1000;
const stored = {
  ev_00000000000000a1: { tool: 'get_series', payload: { kind: 'price_series', source: 'Fixture venue', observed_at: day + 5 * 86400, rows: Array.from({ length: 5 }, (_, i) => ({ time: day + i * 86400, open: 100 + i, high: 104 + i, low: 98 + i, close: 102 + i, volume: 10 + i })) } },
  ev_00000000000000a2: { tool: 'get_thelma_panel', payload: { kind: 'thelma_panel', source: 'Fixture panel', targets: ['MU', 'NVDA', 'AMD'].map((symbol, i) => ({ rank: i + 1, symbol, bucket: 'core', expected_return_pct: [4.2, 3.1, -0.6][i], company_score: [71, 64, 40][i] })) } },
  ev_00000000000000a3: { tool: 'get_research_comparison', payload: { product: 'pinechart', result: { rows: [0.3, 0.1, 0.2].map((threshold, i) => ({ threshold, train: { mean: [1.1, -1.2, 0.4][i], samples: [22, 40, 31][i] }, holdout: { mean: [0.6, -0.9, 0.2][i] } })) }, errors: [{ source: 'replay' }] } },
  ev_00000000000000a4: { tool: 'get_funding', payload: { kind: 'perp_funding', venue: 'hyperliquid', history: Array.from({ length: 6 }, (_, i) => ({ time: day + i * 3600, rate: 0.0001 * (i + 1), premium: -0.0002 * i })), predicted: [{ venue: 'binance', rate: 0.0001 }, { venue: 'bybit', rate: 0.0002 }] } },
};
const evidence = { get: id => { if (!stored[id]) throw new Error(`No evidence ${id} on this desk`); return stored[id]; } };
const tool = createVisualTool({ evidence }), draw = args => tool.handler(args);
const numbersIn = v => (typeof v === 'number' ? [v] : v && typeof v === 'object' ? Object.values(v).flatMap(numbersIn) : []);

test('the model gives a handle, not a kind or rows', () => {
  const props = tool.inputSchema.properties;
  assert.equal(props.kind, undefined, 'no kind to pick');
  assert.equal(props.rows, undefined, 'no rows to re-type');
  assert.deepEqual(tool.inputSchema.required, ['evidence_id']);
});

test('open/high/low/close over time draws candles from the stored rows', async () => {
  const v = await draw({ evidence_id: 'ev_00000000000000a1' });
  assert.equal(v.kind, 'candlestick');
  assert.deepEqual(v.rows.map(r => r.close), [102, 103, 104, 105, 106]);
  assert.match(v.source, /5 rows at rows · evidence ev_00000000000000a1/);
  assert.ok(validateVisual(v), 'the renderer accepts it');
});

test('one contract draws a THELMA-style ranking and a Pinechart-style study', async () => {
  const ranking = await draw({ evidence_id: 'ev_00000000000000a2' }), study = await draw({ evidence_id: 'ev_00000000000000a3', measure: 'holdout.mean' });
  assert.deepEqual([ranking.shape, ranking.kind], ['comparison', 'bar']);
  assert.deepEqual(ranking.rows.map(r => [r.label, r.value]), [['MU · core', 4.2], ['NVDA · core', 3.1], ['AMD · core', -0.6]], 'rank is an id, so the first measure is drawn');
  assert.deepEqual([study.shape, study.kind], ['series', 'time_series']);
  assert.deepEqual(study.rows.map(r => r.value), [-0.9, 0.2, 0.6], 'ordered by the threshold index');
  assert.match(study.assumptions, /1 source error/, 'the result\'s gaps travel with the visual');
});

test('every plotted value is in the stored result', async () => {
  for (const evidence_id of Object.keys(stored)) {
    const v = await draw({ evidence_id }), held = new Set(numbersIn(stored[evidence_id].payload));
    const plotted = (v.rows || []).flatMap(r => [r.value, r.open, r.high, r.low, r.close, r.x, r.y]).filter(Number.isFinite);
    if (v.kind !== 'histogram') for (const n of plotted) assert.ok(held.has(n), `${evidence_id}: ${n} is not in the result`);
  }
});

test('path, measure and the table are the model\'s and person\'s choices; bad ones say what exists', async () => {
  const predicted = await draw({ evidence_id: 'ev_00000000000000a4', path: 'predicted' });
  assert.deepEqual(predicted.rows.map(r => r.label).sort(), ['binance', 'bybit']);
  assert.ok(predicted.rows.every((r, i, a) => i === 0 || a[i - 1].value >= r.value), 'unranked bars read largest first (2026-11-12)');
  const premium = await draw({ evidence_id: 'ev_00000000000000a4', measure: 'premium' });
  assert.equal(premium.unit, 'premium');
  await assert.rejects(draw({ evidence_id: 'ev_00000000000000a4', measure: 'basis' }), /basis is not a numeric column at history; columns: rate, premium/);
  await assert.rejects(draw({ evidence_id: 'ev_00000000000000a4', path: 'current' }), /No list of records at current/);
  await assert.rejects(draw({ evidence_id: 'ev_00000000000000ff' }), /No evidence/);
  const grid = await draw({ evidence_id: 'ev_00000000000000a2', measure: '__table' });
  assert.equal(grid.kind, 'data_grid');
  assert.ok(grid.grid.columns.some(c => c.key === 'company_score'));
});

test('the largest record list is found without a path, and many bare values make a distribution', () => {
  assert.equal(shapeRecords(stored.ev_00000000000000a4.payload).path, 'history');
  const many = Array.from({ length: 40 }, (_, i) => ({ value: (i % 7) * 1.5 }));
  const s = shapeOf(many);
  assert.equal(s.shape, 'distribution');
  assert.equal(s.visual.rows.reduce((t, b) => t + b.value, 0), 40, 'every value lands in a bin');
});
