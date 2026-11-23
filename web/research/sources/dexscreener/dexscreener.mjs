// Dexscreener public API (2026-11-08), no key: the DEX pairs that trade one token, with USD price, liquidity, volume,
// buys and sells, and FDV as Dexscreener reports them. Provider figures, not on-chain verification.
const BASE = 'https://api.dexscreener.com/latest/dex/tokens';
const num = v => { const n = Number(v); return Number.isFinite(n) ? n : null; };

export function createDexscreener({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  async function pairs({ token, chain, limit = 8 } = {}) {
    const t = String(token ?? '').trim();
    if (!/^[A-Za-z0-9]{32,66}$/.test(t)) throw new Error('token must be a contract or mint address');
    const response = await fetchImpl(`${BASE}/${t}`, { headers: { accept: 'application/json' }, signal: AbortSignal.timeout(12000) });
    if (!response.ok) throw new Error(`Dexscreener returned HTTP ${response.status}`);
    const body = await response.json();
    const rows = (body.pairs || []).filter(p => !chain || p.chainId === chain).map(p => ({ chain: p.chainId, dex: p.dexId, pair: p.pairAddress, base: p.baseToken?.symbol, quote: p.quoteToken?.symbol, base_is_token: String(p.baseToken?.address).toLowerCase() === t.toLowerCase(),
      price_usd: num(p.priceUsd), liquidity_usd: num(p.liquidity?.usd), volume_24h: num(p.volume?.h24), buys_24h: num(p.txns?.h24?.buys), sells_24h: num(p.txns?.h24?.sells), change_24h_pct: num(p.priceChange?.h24), fdv: num(p.fdv), market_cap: num(p.marketCap), created_at: num(p.pairCreatedAt) && Math.floor(p.pairCreatedAt / 1000) }))
      .sort((a, b) => (b.liquidity_usd ?? 0) - (a.liquidity_usd ?? 0));
    return { pairs: rows.slice(0, Math.min(Math.max(limit, 1), 30)), total_pairs: rows.length, liquidity_usd: rows.reduce((n, p) => n + (p.liquidity_usd ?? 0), 0), volume_24h: rows.reduce((n, p) => n + (p.volume_24h ?? 0), 0), observed_at: Math.floor(now() / 1000) };
  }
  return { pairs };
}
