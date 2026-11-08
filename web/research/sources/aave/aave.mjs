// Aave v3 reserves through Aave's public GraphQL API (2026-11-08), no key: per market and asset, supply and borrow
// APY, utilization, supplied and borrowed USD, and whether the reserve is frozen or paused.
const API = 'https://api.v3.aave.com/graphql';
export const AAVE_CHAINS = Object.freeze({ ethereum: 1, base: 8453, arbitrum: 42161, optimism: 10, polygon: 137, avalanche: 43114, bsc: 56, gnosis: 100, linea: 59144, scroll: 534352, sonic: 146, zksync: 324 });
const QUERY = 'query($ids:[ChainId!]!){ markets(request:{chainIds:$ids}) { name chain { chainId name } reserves { underlyingToken { symbol address } size { usd } isFrozen isPaused supplyInfo { apy { value } } borrowInfo { apy { value } utilizationRate { value } total { usd } borrowingState } } } }';
const num = v => { const n = Number(v); return Number.isFinite(n) ? n : null; };

export function createAave({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  /** Reserves of one asset symbol (USDC, WETH) or all, on the named chains, largest first. */
  async function reserves({ chains = ['ethereum', 'base', 'arbitrum'], asset, min_supply_usd = 100_000, limit = 30 } = {}) {
    const ids = [...new Set([].concat(chains).map(c => AAVE_CHAINS[String(c).toLowerCase()]))];
    if (!ids.length || ids.some(id => !id)) throw new Error(`chains must be among ${Object.keys(AAVE_CHAINS).join(', ')}`);
    const symbol = asset ? String(asset).trim().toUpperCase() : null;
    if (symbol && !/^[A-Z0-9.]{2,12}$/.test(symbol)) throw new Error('asset must be a token symbol such as USDC');
    const response = await fetchImpl(API, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ query: QUERY, variables: { ids } }), signal: AbortSignal.timeout(15000) });
    if (!response.ok) throw new Error(`Aave API returned HTTP ${response.status}`);
    const body = await response.json();
    if (body.errors?.length) throw new Error(`Aave API: ${String(body.errors[0].message).slice(0, 160)}`);
    const rows = (body.data?.markets || []).flatMap(m => (m.reserves || []).map(r => ({ protocol: 'aave', market: m.name, chain: m.chain?.name, chain_id: m.chain?.chainId, asset: r.underlyingToken?.symbol, address: r.underlyingToken?.address,
      supply_usd: num(r.size?.usd), borrow_usd: num(r.borrowInfo?.total?.usd), supply_apy: num(r.supplyInfo?.apy?.value), borrow_apy: num(r.borrowInfo?.apy?.value), utilization: num(r.borrowInfo?.utilizationRate?.value),
      borrowing: r.borrowInfo?.borrowingState ?? null, frozen: !!r.isFrozen, paused: !!r.isPaused })))
      .filter(r => (!symbol || String(r.asset).toUpperCase() === symbol) && (r.supply_usd ?? 0) >= min_supply_usd).sort((a, b) => (b.supply_usd ?? 0) - (a.supply_usd ?? 0));
    return { kind: 'aave_reserves', source: 'Aave v3 public API', observed_at: Math.floor(now() / 1000), asset: symbol, chains: ids, reserves: rows.slice(0, Math.min(Math.max(limit, 1), 100)), more: Math.max(0, rows.length - limit),
      note: 'Variable APYs before incentives, as the Aave API reports them now; frozen or paused reserves take no new supply or borrowing.' };
  }
  return { reserves };
}
