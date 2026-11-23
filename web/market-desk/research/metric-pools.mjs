// Metric pools and quotes (2026-11-09): Metric is an onchain exchange on Ethereum, BNB Chain and Robinhood Chain whose
// pools price against a live reference feed (sources/metric). The pool board ranks funded pools by TVL, volume or
// returns, with tier and feed health; the quote reads one pool's bid, ask and per-bin depth and walks the depth to
// estimate what a dollar size fills at on each side. Its Robinhood Chain stock pools (TSLA/USDG, NVDA/USDG) are a second
// onchain price for the stock tokens beside Robinhood's own.
import { chainIdOf, chainName } from '../../research/sources/metric/metric.mjs';

const SORTS = Object.freeze({ tvl: p => p.tvl_usd, volume: p => p.volume_24h_usd, volume_7d: p => p.volume_7d_usd, apr: p => p.lp_apr_7d_pct, markout: p => p.markout_apr_7d_5m_pct });
const round = (v, d = 2) => (Number.isFinite(v) ? Math.round(v * 10 ** d) / 10 ** d : null);
const words = q => String(q || '').toUpperCase().split(/[\s,]+/).filter(Boolean);
const matches = (p, w) => { const a = String(p.token0.symbol || '').toUpperCase(), b = String(p.token1.symbol || '').toUpperCase(), pair = String(p.pair || '').toUpperCase(); return w.includes('/') ? pair === w : a === w || b === w || a.replace(/B$/, '') === w; };

/** Walk one side of the depth until `input` is spent. Bids take base in and pay quote; asks take quote in and pay base. */
export function walkDepth(levels, input, side) {
  const inKey = side === 'bids' ? 'base' : 'quote', outKey = side === 'bids' ? 'quote' : 'base';
  let prev = { base: 0, quote: 0 };
  for (const l of levels) {
    if (l[inKey] >= input) { const share = (input - prev[inKey]) / (l[inKey] - prev[inKey] || 1), out = prev[outKey] + share * (l[outKey] - prev[outKey]); return { input, output: out, filled: true }; }
    prev = l;
  }
  return { input: prev[inKey], output: prev[outKey], filled: false };
}

/** What `sizeUsd` buys and sells for, against the best price, in basis points. Prices are quote per base. */
export function fillEstimate(q, sizeUsd, { baseUsd, quoteUsd }) {
  const out = {};
  if (q.ask && quoteUsd > 0 && q.asks.length) { const w = walkDepth(q.asks, sizeUsd / quoteUsd, 'asks'), avg = w.output > 0 ? w.input / w.output : null; out.buy = { spend_quote: round(w.input, 6), receive_base: round(w.output, 8), avg_price: round(avg, 6), cost_bps: avg ? round((avg / q.ask - 1) * 1e4, 1) : null, filled: w.filled, filled_usd: round(w.input * quoteUsd, 0) }; }
  if (q.bid && baseUsd > 0 && q.bids.length) { const w = walkDepth(q.bids, sizeUsd / baseUsd, 'bids'), avg = w.input > 0 ? w.output / w.input : null; out.sell = { spend_base: round(w.input, 8), receive_quote: round(w.output, 6), avg_price: round(avg, 6), cost_bps: avg ? round((1 - avg / q.bid) * 1e4, 1) : null, filled: w.filled, filled_usd: round(w.input * baseUsd, 0) }; }
  return out;
}

/** Quote-side depth within `bps` of each best price, in USD. */
export function depthWithin(q, bps, { baseUsd, quoteUsd }) {
  const inside = (levels, key, usd) => { const l = levels.filter(x => x.impact_bps <= bps).at(-1); return l ? Math.round(l[key] * usd) : 0; };
  return { bid_usd: quoteUsd > 0 ? inside(q.bids, 'quote', quoteUsd) : null, ask_usd: quoteUsd > 0 ? inside(q.asks, 'quote', quoteUsd) : null, bps };
}

export function metricTools(metric, { now = () => Date.now() } = {}) {
  async function board({ chain, query = '', sort = 'tvl', tier, healthy_only = false, limit = 25 } = {}) {
    const id = chainIdOf(chain), { pools, total, complete } = await metric.pools({ chainId: id }), w = words(query);
    let rows = pools.filter(p => (!w.length || w.some(x => matches(p, x))) && (!tier || p.tier === tier) && (!healthy_only || p.status === 'healthy'));
    const key = SORTS[sort] || SORTS.tvl, matched = rows.length;
    rows = rows.sort((a, b) => (key(b) ?? -Infinity) - (key(a) ?? -Infinity)).slice(0, Math.min(Math.max(1, limit), 100));
    const by = {}; for (const p of pools) { const c = (by[p.chain] ||= { chain: p.chain, pools: 0, tvl_usd: 0, volume_24h_usd: 0 }); c.pools += 1; c.tvl_usd += p.tvl_usd || 0; c.volume_24h_usd += p.volume_24h_usd || 0; }
    return { kind: 'metric_pools', venue: 'metric', source: 'Metric public API (api.metric.xyz)', chain: id ? chainName(id) : 'all chains', observed_at: Math.floor(now() / 1000), query: query || null, sort: SORTS[sort] ? sort : 'tvl', total, complete, matched,
      chains: Object.values(by).map(c => ({ ...c, tvl_usd: Math.round(c.tvl_usd), volume_24h_usd: Math.round(c.volume_24h_usd) })),
      rows: rows.map(p => ({ pair: p.pair, chain: p.chain, chain_id: p.chain_id, pool: p.pool, tvl_usd: round(p.tvl_usd, 0), volume_24h_usd: round(p.volume_24h_usd, 0), volume_7d_usd: round(p.volume_7d_usd, 0), lp_apr_7d_pct: p.lp_apr_7d_pct, markout_apr_7d_5m_pct: p.markout_apr_7d_5m_pct, tier: p.tier, status: p.status, base_price_usd: p.token0.price_usd, curator: p.curator })),
      presentation_hints: { already_displayed: 'Metric pool board', note: 'The board is on screen; cite the pools that answer the question.' },
      note: 'Pools with $10 or more of TVL. LP APR is the trailing 7-day fee APR; markout APR is what LPs kept from swaps checked against the reference price 5 minutes later, annualized, over 7 days (negative means traders took value). Tier is Metric\'s own green, yellow or red classification. A status other than healthy means the pool is not quotable now (stock pools stop while their market is closed).' };
  }

  async function quote({ chain, pool, pair, size_usd = 10000 } = {}) {
    const id = chainIdOf(chain), { pools } = await metric.pools({ chainId: id });
    let p;
    if (pool) p = pools.find(x => x.pool.toLowerCase() === String(pool).toLowerCase());
    else { const w = words(pair); if (!w.length) throw new Error('give a pool address or a pair such as TSLA/USDG or WETH'); p = pools.filter(x => w.some(y => matches(x, y))).sort((a, b) => (b.tvl_usd || 0) - (a.tvl_usd || 0))[0]; }
    if (!p) throw new Error(`Metric lists no ${pool || pair} pool${id ? ` on ${chainName(id)}` : ''}`);
    const q = await metric.quote(p.chain_id, p.pool, { token0Decimals: p.token0.decimals, token1Decimals: p.token1.decimals });
    const baseUsd = p.token0.price_usd, quoteUsd = p.token1.price_usd, size = Math.min(Math.max(Number(size_usd) || 10000, 10), 10_000_000);
    const mid = q.bid && q.ask ? (q.bid + q.ask) / 2 : null, ref = baseUsd && quoteUsd ? baseUsd / quoteUsd : null;
    return { kind: 'metric_quote', venue: 'metric', source: 'Metric public API (api.metric.xyz)', chain: p.chain, chain_id: p.chain_id, pair: p.pair, pool: p.pool, base: p.token0.symbol, quote_token: p.token1.symbol, observed_at: q.time,
      status: q.status, quotable: q.status === 'healthy' && !!(q.bid || q.ask), bid: q.bid, ask: q.ask, mid: round(mid, 8), spread_bps: mid ? round((q.ask - q.bid) / mid * 1e4, 2) : null,
      reference_price: round(ref, 8), mid_vs_reference_bps: mid && ref ? round((mid / ref - 1) * 1e4, 1) : null, base_price_usd: baseUsd, tvl_usd: p.tvl_usd, tier: p.tier,
      base_available: q.base_available, quote_available: q.quote_available, size_usd: size, fill: q.bid || q.ask ? fillEstimate(q, size, { baseUsd, quoteUsd }) : {},
      depth_50bps: q.bid || q.ask ? depthWithin(q, 50, { baseUsd, quoteUsd }) : null, bids: q.bids.slice(0, 30), asks: q.asks.slice(0, 30),
      presentation_hints: { already_displayed: 'Metric quote card with depth chart', note: 'The quote and depth are on screen; cite bid, ask, spread_bps and the fill estimate.' },
      note: `Bid and ask already include the pool's spread and fees, read at observed_at. Depth is cumulative per pool bin; the fill estimate walks it for ${size.toLocaleString('en-US')} USD a side, valued at Metric's USD prices, and assumes the price does not move before the swap. Reference price is Metric's USD price of the base over the quote. ${q.status === 'healthy' ? '' : `The pool reports ${q.status}, so it is not quotable now.`}`.trim() };
  }

  const read = { readOnlyHint: true, openWorldHint: true }, CHAIN = { type: 'string', maxLength: 20, description: 'ethereum, bsc or robinhood (or 1, 56, 4663); all chains when omitted' };
  return [
    { name: 'metric_pools', description: 'Board of Metric exchange pools (Ethereum, BNB Chain, Robinhood Chain), not what a swap of a given size returns (get_swap_quote): pair, TVL, 24h and 7d volume, 7-day LP APR, markout APR, Metric tier and feed health, ranked and filtered by symbol. Metric pools price against a live reference; its Robinhood Chain stock pools (TSLA/USDG, NVDA/USDG, SPCX/USDG) quote the stock tokens.',
      inputSchema: { type: 'object', additionalProperties: false, properties: { chain: CHAIN, query: { type: 'string', maxLength: 200, description: 'Symbols or pairs to keep (TSLA, WETH/USDG)' }, sort: { type: 'string', enum: Object.keys(SORTS) }, tier: { type: 'string', enum: ['green', 'yellow', 'red'] }, healthy_only: { type: 'boolean' }, limit: { type: 'integer', minimum: 1, maximum: 100 } } },
      annotations: read, handler: board },
    { name: 'metric_quote', description: 'Live bid and ask of one Metric pool with per-bin depth, spread, the mid against Metric\'s reference price, depth within 50 bps, and what a dollar size fills at on each side. Name the pool by address or by pair (TSLA/USDG, WETH/USDG); the deepest matching pool is used.',
      inputSchema: { type: 'object', additionalProperties: false, properties: { chain: CHAIN, pool: { type: 'string', pattern: '^0x[0-9a-fA-F]{40}$' }, pair: { type: 'string', maxLength: 40 }, size_usd: { type: 'number', minimum: 10, maximum: 10000000 } } },
      annotations: read, handler: quote },
  ];
}
