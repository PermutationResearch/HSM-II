// HIP-3 builder markets on Hyperliquid (2026-11-09): trade.xyz is the builder dex "xyz" (stocks, indices, FX and
// commodities as perpetuals: xyz:TSLA, xyz:GOLD, xyz:SP500). Its markets come from Hyperliquid's public info endpoint
// with `dex`, no key; per-market trades, funding, open interest, book, candles and the live feed already take the
// prefixed names. This board lists one dex's markets with mark against oracle, the day's change, funding and size.
const DEX_NAMES = Object.freeze({ xyz: 'trade.xyz' });
const SORTS = Object.freeze({ volume: r => r.volume_24h_usd, open_interest: r => r.open_interest_usd, change: r => Math.abs(r.change_24h_pct ?? 0), funding: r => Math.abs(r.funding_annualized_pct ?? 0), premium: r => Math.abs(r.premium_pct ?? 0) });
const round = (v, d = 2) => (Number.isFinite(v) ? Math.round(v * 10 ** d) / 10 ** d : null);

/** Board rows from Hyperliquid asset contexts, filtered and sorted; the totals cover every listed market. */
export function boardRows(contexts, { query = '', sort = 'volume', limit = 40 } = {}) {
  const wanted = String(query || '').toUpperCase().split(/[\s,]+/).map(w => w.replace(/^[A-Z]+:/, '')).filter(Boolean);
  const all = contexts.map(c => ({ coin: c.coin, symbol: c.coin.includes(':') ? c.coin.split(':')[1] : c.coin, mark: c.mark, oracle: c.oracle,
    change_24h_pct: c.prev_day_price ? round((c.mark / c.prev_day_price - 1) * 100, 3) : null, premium_pct: c.oracle ? round((c.mark / c.oracle - 1) * 100, 4) : null,
    funding_hourly: c.funding_hourly, funding_annualized_pct: Number.isFinite(c.funding_hourly) ? round(c.funding_hourly * 8760 * 100, 3) : null,
    open_interest_usd: Number.isFinite(c.open_interest_usd) ? Math.round(c.open_interest_usd) : null, volume_24h_usd: Number.isFinite(c.volume_24h_usd) ? Math.round(c.volume_24h_usd) : null, max_leverage: c.max_leverage ?? null }));
  // A symbol listed exactly keeps only that market (MU is not MUU); otherwise the word matches inside symbols.
  const pick = w => { const exact = all.filter(r => r.symbol === w); return exact.length ? exact : all.filter(r => r.symbol.includes(w)); };
  const matched = wanted.length ? [...new Set(wanted.flatMap(pick))] : all;
  const key = SORTS[sort] || SORTS.volume;
  const rows = [...matched].sort((a, b) => (key(b) ?? -Infinity) - (key(a) ?? -Infinity) || a.symbol.localeCompare(b.symbol)).slice(0, Math.min(Math.max(1, limit), 150));
  const sum = f => Math.round(all.reduce((s, r) => s + (r[f] || 0), 0));
  return { rows, market_count: all.length, matched: matched.length, open_interest_usd: sum('open_interest_usd'), volume_24h_usd: sum('volume_24h_usd') };
}

export function hip3Tools(hyperliquid, { now = () => Date.now() } = {}) {
  async function board({ dex = 'xyz', query = '', sort = 'volume', limit = 40 } = {}) {
    const d = String(dex || 'xyz').toLowerCase(), [contexts, dexes] = await Promise.all([hyperliquid.contexts({ dex: d }), hyperliquid.dexes().catch(() => [])]);
    if (!contexts.length) throw new Error(`Hyperliquid lists no markets on the ${d} dex${dexes.length ? `; builder dexes: ${dexes.map(x => x.name).join(', ')}` : ''}`);
    const name = DEX_NAMES[d] || dexes.find(x => x.name === d)?.full_name || d, b = boardRows(contexts, { query, sort, limit });
    return { kind: 'builder_perp_markets', venue: 'hyperliquid', source: `Hyperliquid public info (HIP-3 dex ${d})`, dex: d, dex_name: name, observed_at: Math.floor(now() / 1000), query: query || null, sort: SORTS[sort] ? sort : 'volume', ...b,
      dexes: dexes.map(x => ({ name: x.name, full_name: DEX_NAMES[x.name] || x.full_name })),
      presentation_hints: { already_displayed: `${name} market board`, note: 'The board is on screen; cite the rows that answer the question instead of listing them again.' },
      note: `${name} lists perpetuals on Hyperliquid as the builder dex "${d}"; names carry the prefix (${d}:TSLA) and work in the per-market tools (trades, funding, open interest, candles, live feed). Change is the mark against the prior day's price. Premium is the mark against the oracle, which follows the underlying's own market while it trades. Funding is hourly; annualized multiplies by 8,760 without compounding, positive when longs pay.` };
  }
  const read = { readOnlyHint: true, openWorldHint: true };
  // Funding across every main-dex perp (2026-11-10: "which perps have the most extreme funding?" had no tool, since
  // get_funding reads one coin and the board above lists builder dexes).
  async function fundingBoard({ limit = 10 } = {}) {
    const n = Math.min(Math.max(Number.isInteger(limit) ? limit : 10, 1), 30), b = boardRows(await hyperliquid.contexts({ dex: '' }), { sort: 'volume', limit: 150 });
    const rows = b.rows.filter(r => Number.isFinite(r.funding_annualized_pct)).sort((x, y) => y.funding_annualized_pct - x.funding_annualized_pct);
    return { kind: 'perp_funding_board', venue: 'hyperliquid', source: 'Hyperliquid asset contexts (main dex)', observed_at: Math.floor(now() / 1000), markets: rows.length,
      highest: rows.slice(0, n), lowest: rows.slice(-n).reverse(),
      note: 'Current hourly funding per perpetual, the 150 most traded markets by 24 h volume; annualized = hourly x 8760, no compounding. Positive: longs pay shorts.' };
  }
  return [{ name: 'builder_perp_markets', description: 'Board of HIP-3 builder perpetual markets on Hyperliquid, trade.xyz by default (dex xyz: stocks such as TSLA and NVDA, indices such as SP500 and XYZ100, FX such as JPY and EUR, commodities such as GOLD, BRENTOIL and NATGAS): mark and oracle price, 24h change, premium to oracle, funding annualized, open interest and 24h volume per market, sorted and filtered. Also lists the other builder dexes (flx, vntl, km, cash, para...).',
    inputSchema: { type: 'object', additionalProperties: false, properties: { dex: { type: 'string', pattern: '^[a-zA-Z]{2,10}$', description: 'Builder dex name; xyz is trade.xyz (default)' }, query: { type: 'string', maxLength: 200, description: 'Symbols to keep, comma or space separated (TSLA, NVDA, GOLD)' }, sort: { type: 'string', enum: Object.keys(SORTS) }, limit: { type: 'integer', minimum: 1, maximum: 150 } } },
    annotations: read, handler: board },
  { name: 'perp_funding_board', description: 'Rank the funding of Hyperliquid\'s main perpetuals right now: the highest and lowest annualized rates across the 150 most traded markets, with mark, open interest and volume. For one coin\'s history use get_funding.',
    inputSchema: { type: 'object', additionalProperties: false, properties: { limit: { type: 'integer', minimum: 1, maximum: 30, description: 'Rows at each end; default 10' } } }, annotations: { readOnlyHint: true, openWorldHint: true }, handler: fundingBoard }];
}
