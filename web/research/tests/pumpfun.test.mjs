// pump.fun coins (2026-11-11): read when asked from Dexscreener (a coin) and GeckoTerminal (boards), keyless. The stage
// comes from the dex: pumpfun / pump-fun is the bonding curve, pumpswap has graduated. Fake responses shaped like the
// live ones checked on 2026-11-11.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createPumpfun } from '../sources/pumpfun/pumpfun.mjs';
import { SHAPE_BUDGET } from '../core/output-shape.mjs';

const MINT = '7GM6DTUa3q9V2Dv6efRuGhrvW4aDz6Gk2GAgoC4AUTd9', CURVE = '4LYcbqzqfdASS1roudfSnP4Jjh48hEaduRfJ4JZGpump';
const pair = (address, dexId, extra = {}) => ({ chainId: 'solana', dexId, pairAddress: `P${dexId}`, baseToken: { address, name: 'Coin', symbol: 'COIN' }, quoteToken: { symbol: 'SOL' }, priceUsd: '0.00002', marketCap: 2254101, liquidity: { usd: 148288.9 }, volume: { h1: 3193765, h24: 63622056 }, txns: { h1: { buys: 3116, sells: 2900 }, h24: { buys: 1, sells: 1 } }, priceChange: { h1: 4.2 }, pairCreatedAt: 1794000000000, ...extra });
const pool = (mint, dex) => ({ attributes: { name: 'COIN / SOL', address: 'pool', base_token_price_usd: '0.00002', fdv_usd: '4099.38', reserve_in_usd: '1000', volume_usd: { h1: '10', h24: '417289.12' }, transactions: { h1: { buys: 3, sells: 1 }, h24: { buyers: 50, sellers: 20 } }, price_change_percentage: { h24: '-12.5' }, pool_created_at: '2026-11-11T20:00:00Z' }, relationships: { base_token: { data: { id: `solana_${mint}` } }, dex: { data: { id: dex } } } });
function api(routes) {
  const seen = [];
  return { seen, fetchImpl: async url => { seen.push(url); const hit = Object.entries(routes).find(([k]) => url.includes(k)); if (!hit) return new Response('{}', { status: 404 }); const [status, body] = hit[1]; return new Response(JSON.stringify(body), { status }); } };
}

test('a coin by mint says whether it is on the curve or graduated, with Dexscreener\'s market figures', async () => {
  const { fetchImpl, seen } = api({ [`/tokens/v1/solana/${MINT}`]: [200, [pair(MINT, 'pumpswap'), pair(MINT, 'meteora', { liquidity: { usd: 10 } })]] });
  const r = await createPumpfun({ fetchImpl, now: () => 1794500000000 }).token({ mint: MINT });
  assert.equal(r.kind, 'pumpfun_token');
  assert.deepEqual([r.coins[0].stage, r.coins[0].market_cap, r.coins[0].volume_24h, r.coins[0].pairs[0].buys_1h, r.coins[0].pairs[0].pair_created_at], ['graduated (PumpSwap)', 2254101, 63622056, 3116, 1794000000]);
  assert.match(seen[0], /api\.dexscreener\.com\/tokens\/v1\/solana\//);
});

test('a search keeps only pump.fun coins on Solana: curve, graduated or a pump mint', async () => {
  const { fetchImpl } = api({ '/latest/dex/search': [200, { pairs: [pair(CURVE, 'pumpfun'), pair(MINT, 'pumpswap'), pair('So11111111111111111111111111111111111111112', 'raydium'), { ...pair(CURVE, 'pumpfun'), chainId: 'base' }] }] });
  const r = await createPumpfun({ fetchImpl }).token({ query: 'coin' });
  assert.deepEqual(r.coins.map(c => c.stage).sort(), ['bonding curve', 'graduated (PumpSwap)']);
});

test('boards come from GeckoTerminal filtered to pump.fun pools; boosted comes from Dexscreener and is labelled paid', async () => {
  const { fetchImpl, seen } = api({ '/trending_pools': [200, { data: [pool(CURVE, 'pump-fun'), pool(MINT, 'raydium'), pool(MINT, 'pumpswap')], included: [{ id: `solana_${CURVE}`, type: 'token', attributes: { symbol: 'GOLDY' } }] }],
    '/token-boosts/top/v1': [200, [{ chainId: 'solana', tokenAddress: CURVE, totalAmount: 500 }, { chainId: 'solana', tokenAddress: MINT, totalAmount: 900 }, { chainId: 'base', tokenAddress: '0xpump', totalAmount: 1 }]] });
  const p = createPumpfun({ fetchImpl });
  const trending = await p.board({ list: 'trending' });
  assert.deepEqual(trending.rows.map(r => [r.symbol, r.stage]), [['GOLDY', 'bonding curve'], ['COIN', 'graduated (PumpSwap)']], 'the raydium pool is left out; a symbol falls back to the pool name');
  assert.deepEqual([trending.rows[0].market_cap, trending.rows[0].buyers_24h, trending.rows[0].change_24h_pct], [4099.38, 50, -12.5], 'string figures become numbers; market cap falls back to FDV');
  const boosted = await p.board({ list: 'boosted' });
  assert.deepEqual(boosted.rows.map(r => r.mint), [CURVE], 'only pump mints on Solana');
  assert.match(boosted.note, /paid promotion/);
  assert.ok(seen.some(u => u.includes('api.geckoterminal.com')));
});

test('a rate limit and a bad mint say so plainly', async () => {
  const { fetchImpl } = api({ '/trending_pools': [429, {}] });
  await assert.rejects(createPumpfun({ fetchImpl }).board({ list: 'trending' }), /GeckoTerminal rate limit/);
  await assert.rejects(createPumpfun({ fetchImpl }).token({ mint: 'not-a-mint' }), /Solana address/);
  await assert.rejects(createPumpfun({ fetchImpl }).board({ list: 'everything' }), /list must be/);
});

// A live board of 15 rows went over the shaping budget and the model read three of them (2026-11-11).
test('a full default board fits the shaping budget, so the model reads every row', async () => {
  const MINTS = Array.from({ length: 30 }, (_, i) => `${'7GM6DTUa3q9V2Dv6efRuGhrvW4aDz6Gk2GAgoC4A'}${String(1000 + i)}`);
  const { fetchImpl } = api({ '/dexes/pumpswap/pools': [200, { data: MINTS.map(m => pool(m, 'pumpswap')), included: MINTS.map(m => ({ id: `solana_${m}`, type: 'token', attributes: { symbol: 'LONGSYMBOL' } })) }] });
  const b = await createPumpfun({ fetchImpl }).board({ list: 'graduated' });
  assert.equal(b.rows.length, 10, 'ten rows by default');
  assert.ok(JSON.stringify(b).length < SHAPE_BUDGET, `${JSON.stringify(b).length} chars`);
});
