// Morpho lending markets (2026-11-08): supply and borrow rates, utilization and size per market from Morpho's public
// GraphQL API (no key), which indexes the on-chain Morpho Blue markets. On Robinhood Chain (4663) this covers stock
// tokens (NVDA, AAPL, GOOGL, …) and stablecoin collateral lent in USDG. Rates are variable protocol rates before
// rewards. A small market, or one borrowed to its limit, has a rate set by the interest curve rather than by real
// demand, so both are flagged and not presented as a market rate.
const ENDPOINT = 'https://blue-api.morpho.org/graphql';
export const MORPHO_CHAINS = Object.freeze({ robinhood: 4663, ethereum: 1, base: 8453, arbitrum: 42161, optimism: 10, polygon: 137, unichain: 130, hyperevm: 999 });
const MARKET_ID = /^0x[0-9a-f]{64}$/i;
export const THIN_USD = 10_000;
const SATURATED = 0.99;

export function chainId(chain = 'robinhood') {
  const id = typeof chain === 'number' ? chain : MORPHO_CHAINS[String(chain).toLowerCase().replace(/\s+chain$/, '').trim()];
  if (!Object.values(MORPHO_CHAINS).includes(id)) throw new Error(`chain must be one of ${Object.keys(MORPHO_CHAINS).join(', ')}`);
  return id;
}
export function checkMarketId(id) {
  if (typeof id !== 'string' || !MARKET_ID.test(id)) throw new Error('market_id must be a Morpho market id (0x followed by 64 hex characters)');
  return id.toLowerCase();
}
const finite = Number.isFinite;
const lltv = raw => { const n = Number(raw) / 1e18; return finite(n) ? Math.round(n * 10000) / 10000 : null; };

/** One market as the tools return it, with the flags that say whether its rate is a market rate. */
export function marketRow(m, chain) {
  const s = m.state || {};
  const supply = finite(s.supplyAssetsUsd) ? s.supplyAssetsUsd : null, util = finite(s.utilization) ? s.utilization : null;
  const flags = [];
  if (supply === null || supply < THIN_USD) flags.push('thin');
  if (util !== null && util >= SATURATED) flags.push('fully_borrowed');
  return { market_id: m.marketId, chain_id: chain, collateral: m.collateralAsset?.symbol ?? null, loan: m.loanAsset?.symbol ?? null, lltv: lltv(m.lltv),
    supply_usd: supply, borrow_usd: finite(s.borrowAssetsUsd) ? s.borrowAssetsUsd : null, liquidity_usd: finite(s.liquidityAssetsUsd) ? s.liquidityAssetsUsd : null,
    utilization: util, supply_apy: finite(s.supplyApy) ? s.supplyApy : null, borrow_apy: finite(s.borrowApy) ? s.borrowApy : null, observed_at: finite(s.timestamp) ? s.timestamp : null,
    flags, rate_meaningful: flags.length === 0 };
}

export function createMorpho({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  async function query(text, variables) {
    const response = await fetchImpl(ENDPOINT, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ query: text, variables }), signal: AbortSignal.timeout(15000) });
    if (!response.ok) throw new Error(`Morpho API returned HTTP ${response.status}`);
    const body = await response.json();
    if (body.errors?.length) throw new Error(`Morpho API: ${String(body.errors[0].message).slice(0, 200)}`);
    return body.data;
  }

  async function markets({ chain = 'robinhood', collateral, loan, min_supply_usd = 1000, limit = 20 } = {}) {
    const id = chainId(chain), floor = finite(min_supply_usd) && min_supply_usd >= 0 ? min_supply_usd : 1000, max = Math.min(Math.max(Number.isInteger(limit) ? limit : 20, 1), 50);
    const data = await query(`query($w:MarketFilters){markets(first:200,orderBy:SupplyAssetsUsd,orderDirection:Desc,where:$w){items{marketId lltv loanAsset{symbol} collateralAsset{symbol} state{supplyAssetsUsd borrowAssetsUsd liquidityAssetsUsd utilization supplyApy borrowApy timestamp}}}}`,
      { w: { chainId_in: [id], supplyAssetsUsd_gte: floor } });
    // Symbols match exactly (case-insensitive); wrapped variants such as bNVDA are separate tokens, listed only when asked.
    const want = (value, symbol) => !value || String(symbol ?? '').toLowerCase() === String(value).toLowerCase();
    const rows = (data.markets?.items || []).filter(m => m.collateralAsset && want(collateral, m.collateralAsset.symbol) && want(loan, m.loanAsset?.symbol)).map(m => marketRow(m, id));
    const shown = rows.slice(0, max);
    return { kind: 'morpho_markets', source: 'Morpho public API', chain_id: id, chain: Object.keys(MORPHO_CHAINS).find(k => MORPHO_CHAINS[k] === id), collateral: collateral ?? null, loan: loan ?? null,
      min_supply_usd: floor, observed_at: Math.floor(now() / 1000), markets: shown, more: Math.max(0, rows.length - shown.length),
      note: `Variable Morpho rates before rewards, from Morpho's indexer. Markets under $${THIN_USD.toLocaleString()} supplied are thin and markets borrowed to ${SATURATED * 100}% sit at the interest curve's ceiling: their rates are not market rates.` };
  }

  async function history({ market_id, chain = 'robinhood', days = 60, interval = 'DAY' } = {}) {
    const id = chainId(chain), market = checkMarketId(market_id), step = String(interval).toUpperCase();
    if (!['HOUR', 'DAY', 'WEEK'].includes(step)) throw new Error('interval must be HOUR, DAY or WEEK');
    const span = Math.min(Math.max(Number.isInteger(days) ? days : 60, 1), step === 'HOUR' ? 31 : 730) * 86400, end = Math.floor(now() / 1000);
    const options = { startTimestamp: end - span, endTimestamp: end, interval: step };
    const data = await query(`query($id:String!,$c:Int!,$o:TimeseriesOptions){marketById(marketId:$id,chainId:$c){marketId lltv loanAsset{symbol} collateralAsset{symbol} state{supplyAssetsUsd utilization supplyApy borrowApy timestamp}
      historicalState{borrowApy(options:$o){x y} supplyApy(options:$o){x y} utilization(options:$o){x y} supplyAssetsUsd(options:$o){x y}}}}`, { id: market, c: id, o: options });
    const m = data.marketById;
    if (!m) throw new Error('Morpho has no market with that id on this chain');
    // The four series come newest first; join them on their timestamps, oldest first.
    const byTime = new Map();
    for (const [key, list] of Object.entries(m.historicalState || {})) for (const p of list || []) if (finite(p.x) && finite(p.y)) byTime.set(p.x, { ...(byTime.get(p.x) || { time: p.x }), [key]: p.y });
    const rows = [...byTime.values()].sort((a, b) => a.time - b.time).map(r => ({ time: r.time, borrow_apy: r.borrowApy ?? null, supply_apy: r.supplyApy ?? null, utilization: r.utilization ?? null, supply_usd: r.supplyAssetsUsd ?? null }));
    const current = marketRow(m, id);
    return { kind: 'morpho_history', source: 'Morpho public API', chain_id: id, market_id: market, collateral: current.collateral, loan: current.loan, lltv: current.lltv, interval: step, observed_at: end, current, rows,
      note: `Variable Morpho rates before rewards, one point per ${step.toLowerCase()}.${current.rate_meaningful ? '' : ` This market is ${current.flags.map(f => f.replace('_', ' ')).join(' and ')}: its rate is set by the interest curve, not by real demand.`}` };
  }

  return { markets, history };
}
