// Shape measures (owner, 2026-11-12, a Trenches market card drew "is_stock"): a 0/1 column is a flag, never a measure;
// the default measure is the telling one (a price, value or volume), not the first column.
import test from 'node:test';
import assert from 'node:assert/strict';
import { shapeOf, evidenceVisual } from '../core/json-runtime/shape-visual.mjs';

const markets = ['AAPL', 'NVDA', 'TSLA'].map((symbol, i) => ({ symbol, is_stock: 1, holders: [120, 340, 90][i], price_usd: [227.1, 186.4, 402.3][i] }));

test('a 0/1 column is a flag and the default measure is the price', () => {
  const s = shapeOf(markets);
  assert.ok(!s.measures.includes('is_stock'), `measures: ${s.measures}`);
  assert.equal(s.measure, 'price_usd');
});


test('a *_ts or *_at column is a time, not a measure', () => {
  const rows = [{ symbol: 'A', last_ts: 1794470000, first_buy_at: 1794400000, usd_out: 10 }, { symbol: 'B', last_ts: 1794471000, first_buy_at: 1794401000, usd_out: 20 }];
  const s = shapeOf(rows);
  assert.ok(!s.measures.includes('last_ts') && !s.measures.includes('first_buy_at'), `measures: ${s.measures}`);
});

test('a stamp column does not become the axis: a market list stays a comparison', () => {
  const rows = [{ symbol: 'A', last_ts: 1794470000, usd_out: 10 }, { symbol: 'B', last_ts: 1794471000, usd_out: 20 }];
  assert.equal(shapeOf(rows).shape, 'comparison');
});

test('a column that never changes is not charted; with nothing else, the rows are a table', () => {
  const dividends = ['2025-06-11', '2025-09-11', '2025-12-11', '2026-03-11'].map(date => ({ date, amount: 0.01 }));
  const s = shapeOf(dividends);
  assert.deepEqual(s.measures, []);
  assert.equal(s.shape, 'table');
});

test('expiry snapshots compare contracts rather than implying a historical time series', () => {
  const rows = [{expiry:'2026-11-14',days:1,atm_iv_pct:25.49}, {expiry:'2026-12-14',days:31,atm_iv_pct:38.34}];
  const result = shapeOf(rows, {measure:'atm_iv_pct'});
  assert.equal(result.shape, 'comparison');
  assert.equal(result.visual.kind, 'bar');
  assert.deepEqual(result.visual.rows.map(row => row.label), ['2026-11-14','2026-12-14']);
  assert.ok(!result.columns.some(column => column.role === 'time'));
});

test('distinct token snapshots compare symbols instead of charting creation dates as price history', () => {
  const rows=[{symbol:'AAA',mint:'mint-a',created_at:'2026-11-10T00:00:00Z',volume_24h_usd:100},{symbol:'AAA',mint:'mint-b',created_at:'2026-11-11T00:00:00Z',volume_24h_usd:200}];
  const view=shapeOf(rows,{measure:'volume_24h_usd'});
  assert.equal(view.shape,'comparison');
  assert.deepEqual(view.visual.rows.map(r=>r.label),['AAA · mint-a','AAA · mint-b']);
});

test('a single token history may use created_at as its time axis', () => {
  const rows=[{symbol:'AAA',created_at:'2026-11-10T00:00:00Z',price_usd:1},{symbol:'AAA',created_at:'2026-11-11T00:00:00Z',price_usd:2}];
  assert.equal(shapeOf(rows).shape,'series');
});

// Owner, 2026-11-22: liquidations drawn as a line read like a price. Amounts per interval are bars; levels stay lines.
test('liquidations per bar draw as paired long/short bars, volume as bars, and a price as a line', () => {
  const t0 = 1795300000, liq = [0, 1, 2].map(i => ({ time: t0 + i * 3600, long_usd: [5, 0, 9][i], short_usd: [2, 7, 1][i] }));
  const paired = shapeOf(liq);
  assert.equal(paired.shape, 'paired');
  assert.deepEqual([paired.visual.kind, paired.visual.style, paired.visual.series_names], ['time_series', 'bars', ['long usd', 'short usd']]);
  assert.deepEqual(paired.visual.rows.map(r => [r.value, r.after]), [[5, 2], [0, 7], [9, 1]]);
  const one = shapeOf(liq, { measure: 'short_usd' });
  assert.deepEqual([one.shape, one.visual.style], ['series', 'bars'], 'one side alone is still bars');
  const volume = shapeOf([0, 1, 2].map(i => ({ time: t0 + i * 86400, volume: [3, 8, 4][i] })));
  assert.equal(volume.visual.style, 'bars');
  const price = shapeOf([0, 1, 2].map(i => ({ time: t0 + i * 86400, price_usd: [3, 8, 4][i], open_interest_usd: [1, 2, 3][i] })));
  assert.deepEqual([price.shape, price.visual.style], ['series', undefined], 'a price is a level, drawn as a line');
});

test('a time series the model asks for gets the same bars, and the pair never shows "__pair" as its unit', () => {
  const t0 = 1795300000, rows = [0, 1, 2].map(i => ({ time: t0 + i * 3600, long_usd: [5, 0, 9][i], short_usd: [2, 7, 1][i] }));
  const asked = evidenceVisual({ evidence_id: 'ev_t', tool: 'liquidation_history', payload: { rows }, kind: 'time_series', columns: ['long_usd', 'short_usd'] });
  assert.deepEqual([asked.kind, asked.style, asked.series_names], ['time_series', 'bars', ['long usd', 'short usd']]);
  const shaped = evidenceVisual({ evidence_id: 'ev_t', tool: 'liquidation_history', payload: { rows } });
  assert.deepEqual([shaped.style, shaped.unit], ['bars', '']);
  const prices = evidenceVisual({ evidence_id: 'ev_t', tool: 'quotes', payload: { rows: rows.map(r => ({ time: r.time, price_usd: r.long_usd + 1 })) }, kind: 'time_series' });
  assert.equal(prices.style, undefined, 'a price asked for as a time series stays a line');
});

// Owner, 2026-11-22: funding is paid per interval and swings around zero, so it is drawn as bars by default, rate or
// not; the reader can still switch to a line or an area.
test('funding draws as bars by default, whether shaped or asked for, and a plain rate stays a line', () => {
  const t0 = 1795300000, rows = [0, 1, 2].map(i => ({ time: t0 + i * 28800, funding_rate: [0.0001, -0.00004, 0.00007][i], interest_rate: [4.1, 4.2, 4.15][i] }));
  assert.deepEqual([shapeOf(rows, { measure: 'funding_rate' }).visual.style, shapeOf(rows, { measure: 'interest_rate' }).visual.style], ['bars', undefined]);
  const asked = evidenceVisual({ evidence_id: 'ev_f', tool: 'get_funding', payload: { rows }, kind: 'time_series', measure: 'funding_rate' });
  assert.equal(asked.style, 'bars');
});
