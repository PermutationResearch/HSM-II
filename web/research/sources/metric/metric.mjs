// Metric (2026-11-09): an onchain exchange whose pools price against a live reference feed instead of a curve, on
// Ethereum, BNB Chain and Robinhood Chain. Its public API (api.metric.xyz, no key) lists every funded pool with TVL,
// volume, LP APR, markout, tier and feed health, and quotes a pool's bid and ask with per-bin depth. The maker quote
// endpoint needs a key and is not used. Never send an Authorization header: a missing or placeholder key makes even
// the public endpoints answer 401. Prices are Q64.64 (token1 per whole token0 = value / 2^64); amounts are raw units.
const API = 'https://api.metric.xyz/public/v1';
export const METRIC_CHAINS = Object.freeze({ ethereum: 1, eth: 1, mainnet: 1, bsc: 56, bnb: 56, 'bnb chain': 56, robinhood: 4663, 'robinhood chain': 4663 });
const CHAIN_NAMES = { 1: 'Ethereum', 56: 'BNB Chain', 4663: 'Robinhood Chain' };
const CLOSED_ASK = 340282366920938463463374607431768211455n, Q64 = 1n << 64n;

export function chainIdOf(value) {
  if (value === undefined || value === null || value === '') return null;
  const n = Number(value), id = Number.isInteger(n) ? n : METRIC_CHAINS[String(value).trim().toLowerCase()];
  if (!CHAIN_NAMES[id]) throw new Error('chain must be ethereum, bsc or robinhood (chain id 1, 56 or 4663)');
  return id;
}
export const chainName = id => CHAIN_NAMES[id] || String(id);

/** A Q64.64 price as a number; null for a closed side (0 on the bid, 2^128 - 1 on the ask). */
export function q64(value) {
  if (value === undefined || value === null) return null;
  const v = BigInt(value);
  if (v === 0n || v === CLOSED_ASK) return null;
  return Number(v * 10n ** 18n / Q64) / 1e18;
}
/** A raw token amount in whole tokens. */
export const units = (raw, decimals) => (raw === undefined || raw === null || !Number.isInteger(decimals) ? null : Number(BigInt(raw) * 10n ** 9n / 10n ** BigInt(decimals)) / 1e9);

const bps = v => (Number.isFinite(v) ? v / 100 : null);
function pool(p) {
  const id = METRIC_CHAINS[String(p.chain || '').toLowerCase()] ?? null, m = p.markoutByWindow?.['7d']?.byHorizon?.['5m'];
  return { chain_id: id, chain: chainName(id), pair: p.pair, pool: p.poolAddress, created: p.createdTimestamp ?? null,
    token0: { address: p.token0, symbol: p.token0Symbol ?? null, name: p.token0Name ?? null, decimals: p.token0Decimals ?? null, price_usd: p.token0FiatPrice ?? null },
    token1: { address: p.token1, symbol: p.token1Symbol ?? null, name: p.token1Name ?? null, decimals: p.token1Decimals ?? null, price_usd: p.token1FiatPrice ?? null },
    tvl_usd: p.tvlFiat ?? null, volume_24h_usd: p.volumeByWindow?.['24h'] ?? null, volume_7d_usd: p.volumeByWindow?.['7d'] ?? null, volume_30d_usd: p.volumeByWindow?.['30d'] ?? null,
    swaps_24h: p.analytics24h?.swapTxCount ?? null, fees_24h_usd: p.analytics24h?.feesFiat ?? null, lp_apr_7d_pct: bps(p.aprBps7d), trading_pnl_apr_7d_pct: bps(p.tradingPnlAprBps7d),
    markout_7d_5m_usd: m?.markoutFiat ?? null, markout_apr_7d_5m_pct: bps(m?.aprBps), tier: p.classificationSummary?.tierQualification ?? null, reasons: p.classificationSummary?.reasonCodes || [],
    status: p.priceProviderStatus ?? 'unknown', paused: Number(p.pauseLevel) > 0, locked_pricing: !!p.lockedPricing, curator: p.adminUsername ?? null, verified_curator: !!p.verifiedAdmin };
}

export function createMetric({ fetchImpl = fetch, now = () => Date.now(), sleep = ms => new Promise(r => setTimeout(r, ms)), gapMs = 150, api = API, cacheMs = 120000 } = {}) {
  let chain = Promise.resolve(), last = 0;
  const cache = new Map();
  function request(path, { method = 'GET', body } = {}) {
    const run = async () => {
      const wait = last + gapMs - now();
      if (wait > 0) await sleep(wait);
      last = now();
      const response = await fetchImpl(`${api}${path}`, { method, headers: { accept: 'application/json', ...(body ? { 'content-type': 'application/json' } : {}) }, body: body ? JSON.stringify(body) : undefined, signal: AbortSignal.timeout(20000) });
      const data = await response.json().catch(() => null);
      if (response.status === 429) throw new Error('Metric is rate limiting this client; try again shortly');
      if (!response.ok) throw new Error(`Metric: ${String(data?.error || `HTTP ${response.status}`).slice(0, 160)}`);
      return data;
    };
    const p = chain.then(run, run);
    chain = p.catch(() => {});
    return p;
  }

  /** Every funded pool (TVL of $10 or more), on one chain or all three, newest data first by TVL. Paged 500 at a time. */
  async function pools({ chainId = null, maxPages = 4 } = {}) {
    const key = `pools:${chainId ?? 'all'}`, hit = cache.get(key);
    if (hit && now() - hit.at < cacheMs) return hit.value;
    const base = chainId ? `/evm/${chainId}/metadata` : '/evm/metadata', out = [];
    let offset = 0, total = 0, complete = false;
    for (let page = 0; page < maxPages; page++) {
      const r = await request(`${base}?count=500&offset=${offset}&sortBy=tvl&include24h=true`);
      out.push(...(r.data || []).map(pool)); total = r.total ?? out.length;
      if (r.nextOffset === null || r.nextOffset === undefined) { complete = true; break; }
      offset = r.nextOffset;
    }
    const value = { pools: out, total, complete, observed_at: Math.floor(now() / 1000) };
    cache.set(key, { at: now(), value });
    return value;
  }

  /** One pool's bid and ask with per-bin depth, in whole tokens. A side the pool will not trade is null. */
  async function quote(chainId, address, { token0Decimals, token1Decimals } = {}) {
    if (!/^0x[0-9a-fA-F]{40}$/.test(String(address))) throw new Error('pool must be a 0x pool address');
    const r = await request(`/evm/${chainId}/${address}/bid_ask?depth=true`);
    const level = (side, l) => { const out = units(l.cumulativeVolume, side === 'bids' ? token1Decimals : token0Decimals), input = units(l.cumulativeInputVolume, side === 'bids' ? token0Decimals : token1Decimals);
      return { bin: l.binIdx, price: q64(l.price), impact_bps: Number(l.priceImpactE6) / 100, base: side === 'bids' ? input : out, quote: side === 'bids' ? out : input }; };
    const side = name => { const rows = (r.depth?.[name] || []).map(l => level(name, l)); return rows.filter((l, i) => i === 0 || l.base !== rows[i - 1].base); };
    return { pair: r.pair, pool: r.poolAddress, status: r.priceProviderStatus, bid: q64(r.bidAdj), ask: q64(r.askAdj), time: r.serverTs ?? Math.floor(now() / 1000),
      base_available: units(r.totalToken0Available, token0Decimals), quote_available: units(r.totalToken1Available, token1Decimals), bids: side('bids'), asks: side('asks') };
  }
  return { request, pools, quote };
}
