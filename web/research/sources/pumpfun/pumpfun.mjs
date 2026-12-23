// pump.fun coins (2026-11-11), keyless and read when asked. pump.fun's own API sits behind Cloudflare for non-browser
// clients, so a coin is read from Dexscreener (pairs by mint or search; dexId pumpfun is still on the bonding curve,
// pumpswap has graduated) and the boards from GeckoTerminal (dex pump-fun is the curve, pumpswap the graduated pools).
// No live launch stream, holder list or curve percent: provider figures, not on-chain verification.
const DEX = 'https://api.dexscreener.com', GECKO = 'https://api.geckoterminal.com/api/v2';
const MINT = /^[1-9A-HJ-NP-Za-km-z]{32,44}$/;
const PUMP_DEXES = new Set(['pump-fun', 'pumpswap']);
const num = v => { const n = Number(v); return v === null || v === undefined || v === '' || !Number.isFinite(n) ? null : n; };
const stageOf = dex => (dex === 'pumpfun' || dex === 'pump-fun' ? 'bonding curve' : dex === 'pumpswap' ? 'graduated (PumpSwap)' : `trading on ${dex}`);

export function createPumpfun({ fetchImpl = fetch, now = () => Date.now() } = {}) {
  async function json(url, source) {
    let response;
    try { response = await fetchImpl(url, { headers: { accept: 'application/json' }, signal: AbortSignal.timeout(12000) }); }
    catch (e) { throw new Error(`${source} is not answering (${e.cause?.code || e.message})`); }
    if (response.status === 429) throw new Error(`${source} rate limit reached; try again in a minute`);
    if (!response.ok) throw new Error(`${source} returned HTTP ${response.status}`);
    return response.json();
  }
  const observed = () => Math.floor(now() / 1000);
  const pairRow = p => ({ dex: p.dexId, stage: stageOf(p.dexId), pair: p.pairAddress, quote: p.quoteToken?.symbol ?? null, price_usd: num(p.priceUsd), market_cap: num(p.marketCap), fdv: num(p.fdv), liquidity_usd: num(p.liquidity?.usd),
    volume_1h: num(p.volume?.h1), volume_24h: num(p.volume?.h24), buys_1h: num(p.txns?.h1?.buys), sells_1h: num(p.txns?.h1?.sells), buys_24h: num(p.txns?.h24?.buys), sells_24h: num(p.txns?.h24?.sells),
    change_5m_pct: num(p.priceChange?.m5), change_1h_pct: num(p.priceChange?.h1), change_24h_pct: num(p.priceChange?.h24), pair_created_at: num(p.pairCreatedAt) === null ? null : Math.floor(p.pairCreatedAt / 1000), url: p.url ?? null });

  /** One coin by mint, or the pump.fun coins a search (name or symbol) finds. */
  async function token({ mint, query, limit = 8 } = {}) {
    const m = String(mint ?? '').trim(), q = String(query ?? '').trim();
    if (!m && !q) throw new Error('mint (a Solana address) or query (a name or symbol) is required');
    if (m && !MINT.test(m)) throw new Error('mint must be a Solana address');
    const pairs = m ? await json(`${DEX}/tokens/v1/solana/${m}`, 'Dexscreener') : (await json(`${DEX}/latest/dex/search?q=${encodeURIComponent(q)}`, 'Dexscreener')).pairs || [];
    const pump = (Array.isArray(pairs) ? pairs : []).filter(p => p.chainId === 'solana' && (m || p.dexId === 'pumpfun' || p.dexId === 'pumpswap' || String(p.baseToken?.address).endsWith('pump')));
    const coins = new Map();
    for (const p of pump) {
      const key = p.baseToken?.address; if (!key) continue;
      const c = coins.get(key) ?? { mint: key, name: p.baseToken?.name ?? null, symbol: p.baseToken?.symbol ?? null, socials: (p.info?.socials || []).map(s => s.url).slice(0, 4), websites: (p.info?.websites || []).map(s => s.url).slice(0, 2), pairs: [] };
      c.pairs.push(pairRow(p)); coins.set(key, c);
    }
    const rows = [...coins.values()].map(c => { c.pairs.sort((a, b) => (b.liquidity_usd ?? 0) - (a.liquidity_usd ?? 0)); return { ...c, stage: c.pairs[0]?.stage ?? null, ...['price_usd', 'market_cap', 'liquidity_usd', 'volume_24h'].reduce((o, k) => ({ ...o, [k]: c.pairs[0]?.[k] ?? null }), {}) }; })
      .sort((a, b) => (b.volume_24h ?? 0) - (a.volume_24h ?? 0)).slice(0, Math.min(Math.max(limit, 1), 20));
    if (!rows.length) throw new Error(m ? `Dexscreener lists no pair for ${m}` : `No pump.fun coin matches "${q}" on Dexscreener`);
    return { kind: 'pumpfun_token', source: 'Dexscreener', query: m || q, observed_at: observed(), coins: rows,
      note: 'Stage from the pair\'s dex: pumpfun is still on the bonding curve, pumpswap has graduated. Market cap, liquidity and volume are Dexscreener\'s figures; no holder list.' };
  }

  const poolRow = (p, tokens) => {
    const a = p.attributes || {}, mint = String(p.relationships?.base_token?.data?.id || '').replace(/^solana_/, ''), t = tokens.get(p.relationships?.base_token?.data?.id), dex = p.relationships?.dex?.data?.id ?? null;
    // Lean rows (2026-11-11): 15 rows of 19 fields went over the shaping budget, so the model read only three of them.
    return { symbol: t?.symbol ?? String(a.name ?? '').split(' / ')[0] ?? null, mint: mint || null, stage: dex ? stageOf(dex) : null, price_usd: num(a.base_token_price_usd), market_cap: num(a.market_cap_usd) ?? num(a.fdv_usd), liquidity_usd: num(a.reserve_in_usd),
      volume_1h: num(a.volume_usd?.h1), volume_24h: num(a.volume_usd?.h24), buyers_24h: num(a.transactions?.h24?.buyers), sellers_24h: num(a.transactions?.h24?.sellers),
      change_1h_pct: num(a.price_change_percentage?.h1), change_24h_pct: num(a.price_change_percentage?.h24), created_at: a.pool_created_at ? Math.floor(Date.parse(a.pool_created_at) / 1000) : null };
  };
  const LISTS = { trending: `${GECKO}/networks/solana/trending_pools?include=base_token,dex`, new: `${GECKO}/networks/solana/new_pools?include=base_token,dex`,
    bonding: `${GECKO}/networks/solana/dexes/pump-fun/pools?sort=h24_volume_usd_desc&include=base_token,dex`, graduated: `${GECKO}/networks/solana/dexes/pumpswap/pools?sort=h24_volume_usd_desc&include=base_token,dex` };

  /** A board of pump.fun coins: trending, newest pools, most traded on the curve or after graduating, or boosted. */
  async function board({ list = 'trending', limit = 10 } = {}) {
    const n = Math.min(Math.max(limit, 1), 20);
    if (list === 'boosted') {
      const boosts = (await json(`${DEX}/token-boosts/top/v1`, 'Dexscreener')).filter?.(b => b.chainId === 'solana' && String(b.tokenAddress).endsWith('pump')) ?? [];
      return { kind: 'pumpfun_board', list, source: 'Dexscreener boosts', observed_at: observed(), rows: boosts.slice(0, n).map(b => ({ mint: b.tokenAddress, boost_total: num(b.totalAmount), description: String(b.description ?? '').slice(0, 160) || null, url: b.url ?? null })),
        note: 'Boosts are paid promotion on Dexscreener, not organic interest. Read a coin with pumpfun_token for its market figures.' };
    }
    if (!LISTS[list]) throw new Error('list must be trending, new, bonding, graduated or boosted');
    const body = await json(LISTS[list], 'GeckoTerminal'), tokens = new Map((body.included || []).filter(i => i.type === 'token').map(i => [i.id, i.attributes || {}]));
    const rows = (body.data || []).filter(p => PUMP_DEXES.has(p.relationships?.dex?.data?.id)).map(p => poolRow(p, tokens)).slice(0, n);
    return { kind: 'pumpfun_board', list, source: 'GeckoTerminal', observed_at: observed(), rows,
      note: `${list === 'trending' || list === 'new' ? 'Solana-wide list filtered to pump.fun pools, so it can hold fewer rows than asked. ' : ''}Dex pump-fun is the bonding curve, pumpswap graduated. Provider figures; no holder list or curve percent.` };
  }
  return { token, board };
}

const object = (properties = {}, required = []) => ({ type: 'object', properties, required, additionalProperties: false });

export function pumpfunTools(pumpfun) {
  return [
    { name: 'pumpfun_token', description: 'Check a pump.fun coin by Solana mint, or find pump.fun coins by name or symbol: whether it is still on the bonding curve or has graduated to PumpSwap, price, market cap, liquidity, 1 h and 24 h volume, buys and sells, price change and pair age, from Dexscreener.', inputSchema: object({ mint: { type: 'string', pattern: '^[1-9A-HJ-NP-Za-km-z]{32,44}$' }, query: { type: 'string', maxLength: 40 }, limit: { type: 'integer', minimum: 1, maximum: 20 } }), annotations: { readOnlyHint: true, openWorldHint: true }, handler: args => pumpfun.token(args) },
    { name: 'pumpfun_board', description: 'List pump.fun coins: trending (Solana trending pools on pump.fun), new (newest pump.fun pools), bonding (most traded still on the curve), graduated (most traded on PumpSwap) or boosted (paid Dexscreener promotion), with price, market cap, liquidity, volume and buyers, from GeckoTerminal.', inputSchema: object({ list: { type: 'string', enum: ['trending', 'new', 'bonding', 'graduated', 'boosted'] }, limit: { type: 'integer', minimum: 1, maximum: 20 } }), annotations: { readOnlyHint: true, openWorldHint: true }, handler: args => pumpfun.board(args) },
  ];
}
