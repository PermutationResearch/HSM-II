// Watch reports (2026-11-11): the model lays out a desk note of several items, and every number in it is read from a
// stored tool result by reference. Text fields carry words only. Fake evidence store.
import test from 'node:test';
import assert from 'node:assert/strict';
import { resolveWatch, createWatchTool } from '../core/json-runtime/watch-report.mjs';

const T0 = 1794400000;
const STORE = {
  ev_0000000000000001: { tool: 'get_hyperliquid_candles', payload: { coin: 'BTC', candles: [{ time: T0, close: 100 }, { time: T0 + 300, close: 110 }, { time: T0 + 600, close: 95 }, { time: T0 + 900, close: 102 }], change_pct: 2, last_close: 102 } },
  ev_0000000000000002: { tool: 'get_macro_board', payload: { quotes: [{ name: 'Nasdaq', price: '25065.88', change_pct: -0.74 }] } },
  ev_0000000000000003: { tool: 'option_chain', payload: { rows: [{ strike: 99 }] } },
};
const read = id => { if (!STORE[id]) throw new Error(`No evidence ${id}`); return STORE[id]; };
const ref = (n, path, format) => `ev_000000000000000${n}:${path}${format ? `|${format}` : ''}`;

test('every figure, tile and row is read from its stored result, with the field it came from', () => {
  const r = resolveWatch({ title: 'Crypto watch', score: { label: 'win rate', value: ref(1, 'change_pct', 'pct') }, tiles: [{ label: 'Nasdaq', value: ref(2, 'quotes.0.price'), change: ref(2, 'quotes.0.change_pct', 'pct') }],
    rows: [{ label: 'BTC', status: 'up', value: ref(1, 'last_close', 'usd'), change: ref(1, 'change_pct', 'pct'), facts: [{ label: 'Strike', value: ref(3, 'rows.0.strike', 'usd') }] }] }, read);
  assert.equal(r.kind, 'watch_report');
  assert.deepEqual([r.score.value, r.tiles[0].value.value, r.tiles[0].change.value, r.rows[0].value.value, r.rows[0].facts[0].figure.value], [2, 25065.88, -0.74, 102, 99], 'a numeric string reads as its number');
  assert.equal(r.rows[0].value.source, 'get_hyperliquid_candles: last_close');
});

test('a row\'s line has its high and low, in percent of the first point when asked, and a threshold on the same scale', () => {
  const r = resolveWatch({ title: 'BTC', rows: [{ label: 'BTC', series: { evidence_id: 'ev_0000000000000001', path: 'candles', relative: true }, threshold: { value: ref(3, 'rows.0.strike'), label: 'Strike' } }] }, read);
  const s = r.rows[0].series;
  assert.equal(s.points.length, 4);
  assert.deepEqual([s.high.x, Math.round(s.high.y), s.high.raw, s.low.x, s.low.raw], [T0 + 300, 10, 110, T0 + 600, 95]);
  assert.equal(Math.round(r.rows[0].threshold.y), -1, 'the strike of 99 sits one percent under the first close of 100');
});

test('a figure typed into a label, note or footnote is refused, and a reference that holds no number names itself', () => {
  assert.throws(() => resolveWatch({ title: 'Watch', notes: [{ label: 'Reflection', text: 'The Nasdaq fell 0.7% and helped.' }], rows: [{ label: 'BTC' }] }, read), /notes\[0\]\.text.*states a number/);
  assert.throws(() => resolveWatch({ title: 'Watch', rows: [{ label: 'BTC', value: ref(1, 'coin') }] }, read), /rows\[0\]\.value: ev_0000000000000001 coin is not a number/);
  assert.throws(() => resolveWatch({ title: 'Watch', rows: [{ label: 'BTC', series: { evidence_id: 'ev_0000000000000003', path: 'rows' } }] }, read), /not a list of points|no numeric points/);
  assert.doesNotThrow(() => resolveWatch({ title: 'Watch', notes: [{ label: 'Reflection', text: 'A bearish tape also helped the strategy.' }], rows: [{ label: 'BTC' }] }, read));
});

test('the tool reads the evidence store it is given and returns the card to draw', async () => {
  const tool = createWatchTool({ evidence: { get: read } });
  assert.equal(tool.name, 'present_watch');
  const card = await tool.handler({ title: 'Watch', rows: [{ label: 'BTC', value: ref(1, 'last_close', 'usd') }] });
  assert.equal(card.rows[0].value.value, 102);
});

test('a reference that is not ev_<id>:<path>|<format> is refused with the expected shape', () => {
  assert.throws(() => resolveWatch({ title: 'Watch', rows: [{ label: 'BTC', value: 'ev_0000000000000001 last_close' }] }, read), /is not a reference like ev_0123456789abcdef:rows\.3\.close\|usd/);
  assert.throws(() => resolveWatch({ title: 'Watch', rows: [{ label: 'BTC', value: 'ev_0000000000000001:last_close|euros' }] }, read), /is not a reference/);
});
