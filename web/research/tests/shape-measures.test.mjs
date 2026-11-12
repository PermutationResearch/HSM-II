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

