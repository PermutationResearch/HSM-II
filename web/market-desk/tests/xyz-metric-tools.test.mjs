// trade.xyz board and Metric tools (2026-11-09): the board's change, premium and annualized funding, an exact symbol
// keeping only its market (MU is not MUU), totals over every market; a Metric fill estimate walked through the depth by
// hand, an order larger than the pool marked as partly filled, depth within 50 bps, the deepest pool chosen for a pair,
// and a pool whose feed is down quoted as not quotable with no prices.
import test from 'node:test';
import assert from 'node:assert/strict';
import { boardRows, hip3Tools } from '../research/hip3-markets.mjs';
import { walkDepth, fillEstimate, depthWithin, metricTools } from '../research/metric-pools.mjs';

const ctx = (coin, mark, prev, oracle, funding, oiUsd, vol) => ({ coin, mark, prev_day_price: prev, oracle, funding_hourly: funding, open_interest_usd: oiUsd, volume_24h_usd: vol, max_leverage: 10 });
const CONTEXTS = [ctx('xyz:MU', 110, 100, 100, 0.00001, 1000, 500), ctx('xyz:MUU', 50, 50, 50, 0, 200, 900), ctx('xyz:TSLA', 95, 100, 95, -0.00002, 3000, 100)];

test('board rows: change against the prior day, premium against the oracle, funding annualized hourly', () => {
  const b = boardRows(CONTEXTS, { sort: 'volume' });
  assert.deepEqual(b.rows.map(r => r.symbol), ['MUU', 'MU', 'TSLA'], 'sorted by 24h volume');
  const mu = b.rows.find(r => r.symbol === 'MU');
  assert.equal(mu.change_24h_pct, 10);
  assert.equal(mu.premium_pct, 10);
  assert.equal(mu.funding_annualized_pct, 8.76);
  assert.deepEqual([b.market_count, b.open_interest_usd, b.volume_24h_usd], [3, 4200, 1500], 'totals cover every market');
});

test('an exact symbol keeps only its market; a partial word matches inside symbols', () => {
  assert.deepEqual(boardRows(CONTEXTS, { query: 'mu' }).rows.map(r => r.symbol), ['MU']);
  assert.deepEqual(boardRows(CONTEXTS, { query: 'xyz:tsla, MU' }).rows.map(r => r.symbol).sort(), ['MU', 'TSLA']);
  assert.deepEqual(boardRows(CONTEXTS, { query: 'TS' }).rows.map(r => r.symbol), ['TSLA']);
  assert.deepEqual(boardRows(CONTEXTS, { sort: 'change' }).rows.map(r => r.symbol), ['MU', 'TSLA', 'MUU'], 'largest move either way first');
});

test('the board reads the dex it was asked for and names trade.xyz', async () => {
  let asked;
  const [tool] = hip3Tools({ contexts: async ({ dex }) => { asked = dex; return CONTEXTS; }, dexes: async () => [{ name: 'xyz', full_name: 'XYZ' }, { name: 'flx', full_name: 'Felix Exchange' }] });
  const r = await tool.handler({});
  assert.equal(asked, 'xyz');
  assert.equal(r.dex_name, 'trade.xyz');
  assert.deepEqual(r.dexes.map(d => d.full_name), ['trade.xyz', 'Felix Exchange']);
});

// Two ask bins: 1 base for 2000 quote, then 1 more for 2010. Two bid bins: 1 base for 1990, then 1 more for 1980.
const QUOTE = { bid: 1990, ask: 2000, asks: [{ base: 1, quote: 2000, impact_bps: 0 }, { base: 2, quote: 4010, impact_bps: 50 }], bids: [{ base: 1, quote: 1990, impact_bps: 0 }, { base: 2, quote: 3970, impact_bps: 60 }] };

test('a fill walks the depth into the bin it ends in', () => {
  assert.deepEqual(walkDepth(QUOTE.asks, 3005, 'asks'), { input: 3005, output: 1.5, filled: true }, 'half of the second ask bin');
  const f = fillEstimate(QUOTE, 3005, { baseUsd: 2000, quoteUsd: 1 });
  assert.equal(f.buy.receive_base, 1.5);
  assert.equal(f.buy.avg_price, 2003.333333);
  assert.equal(f.buy.cost_bps, 16.7, 'average price past the ask');
  assert.equal(f.sell.spend_base, 1.5025);
});

test('an order larger than the pool is marked as partly filled', () => {
  const f = fillEstimate(QUOTE, 10000, { baseUsd: 2000, quoteUsd: 1 });
  assert.equal(f.buy.filled, false);
  assert.equal(f.buy.filled_usd, 4010);
  assert.deepEqual(depthWithin(QUOTE, 50, { baseUsd: 2000, quoteUsd: 1 }), { bid_usd: 1990, ask_usd: 4010, bps: 50 });
});

const POOL = (pair, tvl, status = 'healthy') => ({ chain_id: 4663, chain: 'Robinhood Chain', pair, pool: `0x${String(tvl).padStart(40, '0')}`, tvl_usd: tvl, tier: 'green', status, token0: { symbol: pair.split('/')[0], decimals: 18, price_usd: 2000 }, token1: { symbol: 'USDG', decimals: 6, price_usd: 1 } });

test('a pair quotes its deepest pool; a pool whose feed is down is not quotable and shows no prices', async () => {
  let quoted;
  const metric = { pools: async () => ({ pools: [POOL('WETH/USDG', 100), POOL('WETH/USDG', 900), POOL('TSLA/USDG', 50, 'feed_down')] }), quote: async (chain, pool) => { quoted = pool; return pool.endsWith('50') ? { status: 'feed_down', bid: null, ask: null, bids: [], asks: [], time: 1 } : { status: 'healthy', ...QUOTE, time: 1 }; } };
  const [, quote] = metricTools(metric);
  const weth = await quote.handler({ pair: 'weth' });
  assert.equal(quoted, POOL('WETH/USDG', 900).pool, 'the deepest WETH pool');
  assert.equal(weth.spread_bps, 50.13);
  assert.equal(weth.quotable, true);
  const tsla = await quote.handler({ pair: 'TSLA/USDG' });
  assert.equal(tsla.quotable, false);
  assert.equal(tsla.mid, null);
  assert.deepEqual(tsla.fill, {});
  assert.match(tsla.note, /not quotable now/);
});

test('perp_funding_board ranks main-dex funding at both ends (2026-11-10: "the most extreme funding" had no tool)', async () => {
  let asked;
  const ctx = (coin, funding_hourly, volume) => ({ coin, mark: 1, oracle: 1, prev_day_price: 1, funding_hourly, premium: 0, open_interest: 10, volume_24h_usd: volume, max_leverage: 10 });
  const tools = hip3Tools({ contexts: async ({ dex }) => { asked = dex; return [ctx('BTC', 0.0000125, 9e9), ctx('INIT', -0.005, 1e6), ctx('PEPE', 0.0000217, 5e7), ctx('ETH', 0.00001, 4e9)]; }, dexes: async () => [] });
  const board = await tools.find(t => t.name === 'perp_funding_board').handler({ limit: 2 });
  assert.equal(asked, '', 'the main dex, not a builder dex');
  assert.deepEqual(board.highest.map(r => r.symbol), ['PEPE', 'BTC']);
  assert.deepEqual(board.lowest.map(r => r.symbol), ['INIT', 'ETH']);
  assert.equal(board.lowest[0].funding_annualized_pct, -4380, 'annualized = hourly x 8760, in percent');
});
