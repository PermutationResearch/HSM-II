import test from 'node:test';
import assert from 'node:assert/strict';
import { composerVisual } from '../research/composer-visual.mjs';
const visual = payload => composerVisual({ id: 'ev_test', tool: 'reader', created_at: 1700000000, payload });
const table = (result, path) => result.tables.find(item => item.path === path);
const column = (result, path, key) => table(result, path).columns.find(item => item.key === key);

test('macro compares provider percentage changes, while FX history keeps the actual quote/base ratio', () => {
  const macro = visual({ source: 'Hyperliquid public perpetual market contexts', quotes: [{ symbol: 'GOLD', price: 3000, change_pct: 1.2 }, { symbol: 'SP500', price: 6000, change_pct: -0.2 }] });
  assert.equal(macro.unit, '%'); assert.deepEqual(macro.categories.map(row => row.value), [1.2, -0.2]);
  const fx = visual({ kind: 'price_series', series_kind: 'fx', symbol: 'EUR/USD', rows: [{ time: 1700000000, close: 1.1 }, { time: 1700086400, close: 1.2 }] });
  assert.equal(fx.unit, 'USD per EUR'); assert.equal(column(fx, 'rows', 'close').unit, 'USD per EUR');
});

test('lending normalizes documented APY fractions, separates dollars and keeps provider/chain labels distinct', () => {
  const result = visual({ kind: 'lending_compare', rows: [{ protocol: 'aave', chain: 'Ethereum', supply_apy: 0.04, borrow_apy: 0.06, supply_usd: 500 },
    { protocol: 'aave', chain: 'Base', supply_apy: 0.05, borrow_apy: 0.07, supply_usd: 100 }, { protocol: 'morpho', chain: 'Base', supply_apy: 8, rate_meaningful: false }] });
  assert.deepEqual(result.views.map(view => view.unit), ['% APY', '% APY', 'USD']);
  assert.deepEqual(result.categories.map(row => row.value), [4, 5]);
  assert.notEqual(result.categories[0].label, result.categories[1].label);
  assert.equal(table(result, 'rows').rows[0].supply_apy, 4); assert.equal(column(result, 'rows', 'supply_apy').unit, '% APY');
  assert.equal(table(result, 'rows').rows[2].rate_meaningful, false, 'excluded chart observations remain available in the records');
});

test('historical DeFi separates APY, utilization and USD capital, while protocol cards retain monetary units', () => {
  const result = visual({ kind: 'morpho_history', rows: [{ time: 1700000000, supply_apy: 0.03, borrow_apy: 0.05, utilization: 0.7, supply_usd: 100 }, { time: 1700000100, supply_apy: 0.04, borrow_apy: 0.06, utilization: 0.8, supply_usd: 120 }] });
  assert.deepEqual(result.views.map(view => view.unit), ['% APY', '%', 'USD']);
  assert.equal(result.views[0].series.length, 2);
  const protocol = visual({ kind: 'protocol_state', name: 'Protocol', tvl: 100, fees: { h24: 10 }, chains: [{ chain: 'Ethereum', tvl: 90 }, { chain: 'Base', tvl: 10 }] });
  assert.equal(protocol.unit, 'USD'); assert.equal(protocol.fields.find(field => field.id === 'fees.h24').unit, 'USD');
});

test('books name actual tuple columns without mixing size and price; trades graph only prices', () => {
  const book = visual({ kind: 'backpack_book', symbol: 'BTC_USDC', bids: [[90000, 2]], asks: [[90001, 1]], best_bid: 90000 });
  assert.equal(column(book, 'bids', '0').label, 'Price'); assert.equal(column(book, 'bids', '0').unit, 'USDC');
  assert.equal(column(book, 'bids', '1').unit, 'BTC'); assert.equal(book.series, undefined);
  const prediction = visual({ kind: 'polymarket_book', bids: [{ price: 0.086, size: 20 }], asks: [] });
  assert.equal(table(prediction, 'bids').rows[0].price, 8.6); assert.equal(column(prediction, 'bids', 'price').unit, '¢');
  const trades = visual({ kind: 'perp_trades', symbol: 'BTC_USDC_PERP', trades: [{ time: 1700000000, price: 90000, size: 2 }, { time: 1700000100, price: 90001, size: 1 }] });
  assert.equal(trades.unit, 'USDC'); assert.deepEqual(trades.series[0].rows.map(row => row.value), [90000, 90001]);
});

test('onchain metrics keep addresses, transactions and native quantities in separate typed views', () => {
  const result = visual({ kind: 'onchain_metrics', asset: 'BTC', rows: [{ time: '2026-11-28', values: { AdrActCnt: 12, TxCnt: 20, FeeTotNtv: 0.1, SplyCur: 21000000 } }, { time: '2026-11-29', values: { AdrActCnt: 13, TxCnt: 22, FeeTotNtv: 0.2, SplyCur: 21000000 } }] });
  assert.deepEqual(result.views.map(view => view.unit), ['addresses', 'transactions', 'BTC/day', 'BTC']);
  assert.equal(column(result, 'rows', 'values.FeeTotNtv').unit, 'BTC/day');
});

test('saved backtests and correlation studies use actual nested equity and coefficient records', () => {
  const result = visual({ name: 'Saved study', result: { kind: 'series_backtest', win_rate: 0.6, total_return_pct: 12, curve: [{ time: 1700000000, equity: 1 }, { time: 1700000100, equity: 1.12 }] } });
  assert.equal(result.unit, '×'); assert.deepEqual(result.series[0].rows.map(row => row.value), [1, 1.12]);
  assert.equal(result.fields.find(field => field.id === 'result.win_rate').value, 60);
  const correlation = visual({ correlation: 0.4, rolling: [{ time: 1700000000, corr: 0.3 }, { time: 1700000100, corr: 0.4 }], lead_lag: [{ lag: -1, corr: 0.2 }, { lag: 0, corr: 0.4 }] });
  assert.equal(correlation.unit, 'correlation'); assert.deepEqual(correlation.bounds, [-1, 1]);
  assert.equal(correlation.views[1].categories[0].label, '-1 shared bars');
});

test('calendar data creates a timeline, and unknown tools remain readable without inventing charts', () => {
  const calendar = visual({ kind: 'earnings_calendar', reports: [{ date: '2026-11-30', symbol: 'NVDA', time: 'after close', eps_forecast: 2 }] });
  assert.equal(calendar.timeline[0].time, '2026-11-30'); assert.equal(calendar.series, undefined);
  const unknown = visual({ status: 'completed', name: 'Custom capability', result: { observations: [{ name: 'Actual finding', score: 0 }] } });
  assert.equal(visual({ curve: [{ time: 1700000000, equity: 100 }, { time: 1700000100, equity: 110 }] }).series, undefined, 'unclassified equity has no assumed base or currency');
  assert.equal(unknown.kind, 'records'); assert.equal(unknown.status.state, 'completed'); assert.equal(table(unknown, 'result.observations').rows[0].score, 0);
});

test('funding tables and overview values use the same explicit interval and annual basis as charts', () => {
  const result = visual({ kind: 'perp_funding', venue: 'hyperliquid', current: { rate: 0.0001 }, mean_annualized: 0.1, history: [{ time: 1700000000, rate: 0.0001 }, { time: 1700000100, rate: 0.0002 }] });
  assert.equal(table(result, 'history').rows[0].rate, 0.01); assert.equal(column(result, 'history', 'rate').unit, '% per 1h');
  assert.equal(result.fields.find(field => field.id === 'mean_annualized').value, 10);
  assert.match(result.fields.find(field => field.id === 'mean_annualized').unit, /per year/);
});
