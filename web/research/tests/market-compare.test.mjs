// Cross-venue comparisons with fake readers: lending rows from Aave and Morpho with unusable markets never chosen,
// perp basis against each spot venue, and the modeled cost of a position from the book, fees and funding.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createMarketCompare, HYPERLIQUID_BASE_FEES } from '../core/market-compare.mjs';
import { createAave } from '../sources/aave/aave.mjs';

const aaveRows = [
  { protocol: 'aave', market: 'AaveV3Ethereum', chain: 'Ethereum', asset: 'USDC', supply_usd: 2.8e9, supply_apy: 0.036, borrow_apy: 0.044, utilization: 0.9, borrowing: 'ENABLED', frozen: false, paused: false },
  { protocol: 'aave', market: 'AaveV3Base', chain: 'Base', asset: 'USDC', supply_usd: 3e8, supply_apy: 0.09, borrow_apy: 0.12, utilization: 0.95, borrowing: 'ENABLED', frozen: true, paused: false }];
const morphoMarkets = { ethereum: [{ market_id: '0x1', collateral: 'WBTC', loan: 'USDC', supply_usd: 5e7, supply_apy: 0.05, borrow_apy: 0.03, utilization: 0.9, rate_meaningful: true, flags: [] }, { market_id: '0x2', collateral: 'X', loan: 'USDC', supply_usd: 2e6, supply_apy: 0.5, borrow_apy: 0.01, utilization: 1, rate_meaningful: false, flags: ['fully_borrowed'] }], base: [] };
const book = { mid: 100, bids: [{ price: 99.9, size: 50 }, { price: 99.5, size: 1000 }], asks: [{ price: 100.1, size: 50 }, { price: 100.5, size: 1000 }] };

function compare(over = {}) {
  return createMarketCompare({
    aave: { reserves: async () => ({ reserves: aaveRows }) },
    morpho: { markets: async ({ chain }) => { if (chain === 'arbitrum') throw new Error('down'); return { chain, markets: morphoMarkets[chain] || [] }; } },
    hyperliquidPerps: { openInterest: async () => ({ mark_price: 100.2, oracle_price: 100, premium: 0.002, funding: 0.00001 }), funding: async () => ({ current: { rate: 0.00002 }, mean_hourly: 0.00001, history: Array(24).fill({}) }), book: async () => book },
    coinbase: { ticker: async () => ({ price: 100, bid: 99.99, ask: 100.01 }) },
    binance: { bookTicker: async () => { throw new Error('Binance refuses requests from this region (HTTP 451)'); } },
    ...over, now: () => Date.UTC(2026, 10, 8) });
}

test('compare_lending lists both protocols, never picks a frozen reserve or a fully borrowed market as best, and reports a failing chain', async () => {
  const r = await compare().compareLending({ asset: 'usdc', chains: ['ethereum', 'base', 'arbitrum'] });
  assert.deepEqual(r.rows.map(x => x.protocol), ['Aave v3', 'Aave v3', 'Morpho', 'Morpho'], 'largest first');
  assert.equal(r.best_supply.protocol, 'Morpho', 'the 9% frozen Aave reserve and the 50% fully borrowed market are skipped');
  assert.equal(r.best_supply.supply_apy, 0.05);
  assert.equal(r.cheapest_borrow.borrow_apy, 0.03);
  assert.deepEqual(r.errors.map(e => e.venue), ['morpho arbitrum']);
});

test('basis_check: basis against each spot venue that answered, oracle basis, funding annualized; a refused venue is an error, not a zero', async () => {
  const r = await compare().basisCheck({ coin: 'btc' });
  assert.equal(r.spot.length, 1);
  assert.equal(r.spot[0].basis_bps, 20);
  assert.equal(r.oracle_basis_bps, 20);
  assert.equal(r.funding_annualized, Math.round(0.00002 * 8760 * 1e4) / 1e4);
  assert.match(r.errors[0].error, /451/);
});

test('true_cost: fees both ways, both legs walked through the book, funding at the recent mean, and the sign of funding by side', async () => {
  const long = await compare().trueCost({ coin: 'BTC', side: 'long', notional_usd: 10_000, hold_hours: 24 });
  assert.equal(long.fees.usd, 10_000 * HYPERLIQUID_BASE_FEES.taker_bps / 1e4 * 2);
  // Entry buys 50 coins at 100.1 ($5,005) and the rest at 100.5: average about 100.3, so about 30 bps from the mid.
  assert.ok(long.book.entry_bps > 25 && long.book.entry_bps < 35, `entry ${long.book.entry_bps}`);
  assert.equal(long.funding.usd, 2.4, '$10,000 x 0.001% an hour x 24 hours');
  const short = await compare().trueCost({ coin: 'BTC', side: 'short', notional_usd: 10_000, hold_hours: 24 });
  assert.equal(short.funding.usd, -2.4, 'a short receives positive funding');
  assert.equal(long.total_usd, Math.round((long.fees.usd + long.book.usd + long.funding.usd) * 100) / 100);
  const huge = await compare().trueCost({ coin: 'BTC', side: 'long', notional_usd: 1_000_000, hold_hours: 1 });
  assert.ok(huge.book.entry_unfilled_usd > 0);
  await assert.rejects(compare().trueCost({ coin: 'BTC', side: 'up', notional_usd: 100 }), /long or short/);
});

test('Aave reader: filters to the asset and size floor, and surfaces GraphQL errors', async () => {
  const reserve = (symbol, usd) => ({ underlyingToken: { symbol }, size: { usd: String(usd) }, isFrozen: false, isPaused: false, supplyInfo: { apy: { value: '0.03' } }, borrowInfo: { apy: { value: '0.05' }, utilizationRate: { value: '0.8' }, total: { usd: '1' }, borrowingState: 'ENABLED' } });
  const sent = [];
  const aave = createAave({ fetchImpl: async (url, init) => { sent.push(JSON.parse(init.body)); return { ok: true, json: async () => ({ data: { markets: [{ name: 'AaveV3Ethereum', chain: { chainId: 1, name: 'Ethereum' }, reserves: [reserve('USDC', 5e8), reserve('USDC', 50), reserve('WETH', 9e9)] }] } }) }; } });
  const r = await aave.reserves({ chains: ['ethereum'], asset: 'usdc' });
  assert.deepEqual(sent[0].variables, { ids: [1] });
  assert.equal(r.reserves.length, 1);
  assert.equal(r.reserves[0].supply_apy, 0.03);
  const bad = createAave({ fetchImpl: async () => ({ ok: true, json: async () => ({ errors: [{ message: 'bad query' }] }) }) });
  await assert.rejects(bad.reserves({ chains: ['ethereum'] }), /Aave API: bad query/);
  await assert.rejects(aave.reserves({ chains: ['mars'] }), /chains must be among/);
});


test('an unfilled round trip has no complete cost estimate', async () => {
  const r = await compare().trueCost({ coin: 'BTC', side: 'long', notional_usd: 1_000_000 });
  assert.equal(r.total_usd, null, 'the requested size cannot be priced from a partially filled book');
  assert.equal(r.total_bps, null);
  assert.equal(r.book.complete, false);
  assert.ok(r.incomplete_reasons.some(reason => /book/i.test(reason)));
});

test('unavailable funding remains unknown and withholds the total', async () => {
  const hp = { book: async () => book, funding: async () => ({ mean_hourly: null, current: null, history: [] }) };
  const r = await compare({ hyperliquidPerps: hp }).trueCost({ coin: 'BTC', side: 'long', notional_usd: 1000 });
  assert.equal(r.funding.hourly_rate_used, null, 'missing observations are not a zero funding rate');
  assert.equal(r.funding.usd, null);
  assert.equal(r.funding.basis, 'unavailable');
  assert.equal(r.total_usd, null);
  assert.equal(r.book.complete, true);
  assert.ok(r.incomplete_reasons.some(reason => /funding/i.test(reason)));
});

test('a measured zero funding rate stays zero and labels the current-rate fallback', async () => {
  const hp = { book: async () => book, funding: async () => ({ current: { rate: 0 }, history: [] }) };
  const r = await compare({ hyperliquidPerps: hp }).trueCost({ coin: 'BTC', side: 'long', notional_usd: 1000 });
  assert.equal(r.funding.usd, 0);
  assert.equal(r.funding.basis, 'current rate');
  assert.ok(Number.isFinite(r.total_usd));
});
