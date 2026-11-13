// Shape measures (owner, 2026-11-12, a Trenches market card drew "is_stock"): a 0/1 column is a flag, never a measure;
// the default measure is the telling one (a price, value or volume), not the first column.
import test from 'node:test';
import assert from 'node:assert/strict';
import { shapeOf } from '../core/json-runtime/shape-visual.mjs';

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
