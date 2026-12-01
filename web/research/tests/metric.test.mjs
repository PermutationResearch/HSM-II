// Metric reader (2026-11-09): prices are Q64.64 and a closed side is a sentinel, never a price; the reader never sends
// an Authorization header (a missing key makes even public endpoints answer 401); pools page until nextOffset is null;
// depth turns raw units into whole tokens and drops the repeated levels past the pool's liquidity. Also the Hyperliquid
// reader's builder-dex contexts (trade.xyz is dex xyz).
import test from 'node:test';
import assert from 'node:assert/strict';
import { createMetric, q64, units, chainIdOf } from '../sources/metric/metric.mjs';
import { createHyperliquidPerps } from '../sources/hyperliquid-perps/hyperliquid-perps.mjs';

const Q = 2n ** 64n, reply = body => new Response(JSON.stringify(body), { status: 200 });
const raw = (n, d) => String(BigInt(Math.round(n * 1e6)) * 10n ** BigInt(d) / 1000000n);

test('a Q64.64 price reads as token1 per token0; a closed side is null, not zero or a huge number', () => {
  assert.equal(q64(String(2127n * Q + Q / 2n)), 2127.5);
  assert.equal(q64('0'), null);
  assert.equal(q64('340282366920938463463374607431768211455'), null);
  assert.equal(units('1500000', 6), 1.5);
  assert.equal(chainIdOf('Robinhood'), 4663);
  assert.equal(chainIdOf(undefined), null);
  assert.throws(() => chainIdOf('solana'), /ethereum, bsc or robinhood/);
});

test('pools page until nextOffset is null, and no request carries an Authorization header', async () => {
  const seen = [];
  const pool = i => ({ pair: `T${i}/USDG`, chain: 'Robinhood', poolAddress: `0x${String(i).padStart(40, '0')}`, token0Symbol: `T${i}`, token1Symbol: 'USDG', token0Decimals: 18, token1Decimals: 6, token0FiatPrice: 10, token1FiatPrice: 1, tvlFiat: 1000 - i, aprBps7d: 1234, volumeByWindow: { '24h': 50 }, classificationSummary: { tierQualification: 'green', reasonCodes: [] }, priceProviderStatus: 'healthy' });
  const fetchImpl = async (url, init) => { seen.push(init?.headers || {}); const offset = Number(new URL(url).searchParams.get('offset')); return reply(offset === 0 ? { data: [pool(1), pool(2)], total: 3, nextOffset: 2 } : { data: [pool(3)], total: 3, nextOffset: null }); };
  const r = await createMetric({ fetchImpl, gapMs: 0 }).pools({ chainId: 4663 });
  assert.equal(r.pools.length, 3);
  assert.equal(r.complete, true);
  assert.equal(r.pools[0].chain_id, 4663);
  assert.equal(r.pools[0].lp_apr_7d_pct, 12.34, 'basis points become percent');
  assert.ok(seen.every(h => !Object.keys(h).some(k => k.toLowerCase() === 'authorization')), 'no Authorization header');
});

test('depth reads in whole tokens; repeated levels past the liquidity are dropped', async () => {
  const lvl = (bin, price, out, input) => ({ binIdx: bin, price: String(BigInt(Math.round(price * 1e6)) * Q / 1000000n), cumulativeVolume: out, cumulativeInputVolume: input, priceImpactE6: '100' });
  const body = { pair: 'WETH/USDG', poolAddress: '0x' + '1'.repeat(40), priceProviderStatus: 'healthy', bidAdj: String(2000n * Q), askAdj: String(2001n * Q), serverTs: 5,
    depth: { bids: [lvl(-1, 1999, raw(2000, 6), raw(1, 18)), lvl(-2, 1998, raw(3998, 6), raw(2, 18)), lvl(-3, 1997, raw(3998, 6), raw(2, 18))], asks: [lvl(0, 2002, raw(1, 18), raw(2002, 6))] } };
  const q = await createMetric({ fetchImpl: async () => reply(body), gapMs: 0 }).quote(4663, '0x' + '1'.repeat(40), { token0Decimals: 18, token1Decimals: 6 });
  assert.equal(q.bid, 2000);
  assert.equal(q.ask, 2001);
  assert.deepEqual(q.bids.map(l => [l.base, l.quote]), [[1, 2000], [2, 3998]], 'bids: base in, quote out; the repeated third level is gone');
  assert.deepEqual(q.asks.map(l => [l.base, l.quote]), [[1, 2002]], 'asks: quote in, base out');
});

test('builder-dex contexts ask Hyperliquid for that dex and carry the oracle and leverage', async () => {
  let body;
  const fetchImpl = async (_, init) => { body = JSON.parse(init.body); return reply([{ universe: [{ name: 'xyz:TSLA', maxLeverage: 20 }, { name: 'xyz:OLD', isDelisted: true }] }, [{ markPx: '400', oraclePx: '399', prevDayPx: '380', funding: '0.00001', openInterest: '10', dayNtlVlm: '5000', premium: '0.001' }, { markPx: '1' }]]); };
  const rows = await createHyperliquidPerps({ fetchImpl }).contexts({ dex: 'XYZ' });
  assert.deepEqual(body, { type: 'metaAndAssetCtxs', dex: 'xyz' });
  assert.deepEqual(rows.map(r => [r.coin, r.oracle, r.max_leverage, r.open_interest_usd]), [['xyz:TSLA', 399, 20, 4000]], 'the delisted market is left out');
  await assert.rejects(createHyperliquidPerps({ fetchImpl }).contexts({ dex: 'x y' }), /HIP-3 dex name/);
});
