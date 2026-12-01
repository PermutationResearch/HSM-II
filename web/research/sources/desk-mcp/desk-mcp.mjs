// The Robinhood Trenches desk server's public /mcp (2026-11-08): the same public Robinhood Chain data its pages show,
// read over JSON-RPC from the local collector (127.0.0.1:8123 by default). It holds no wallet, session or brokerage
// data. When the collector is not running, calls fail with that said plainly.
export function createDeskMcp({ url = process.env.MARKET_DESK_MCP_URL || 'http://127.0.0.1:8123/mcp', fetchImpl = fetch } = {}) {
  let id = 0;
  async function callTool(name, args = {}) {
    let response;
    try {
      response = await fetchImpl(url, { method: 'POST', headers: { 'content-type': 'application/json', accept: 'application/json, text/event-stream' }, body: JSON.stringify({ jsonrpc: '2.0', id: ++id, method: 'tools/call', params: { name, arguments: args } }), signal: AbortSignal.timeout(20000) });
    } catch (e) { throw new Error(`The desk collector at ${new URL(url).host} is not answering (${e.cause?.code || e.message}); install-desk-collectors.mjs status shows it`); }
    if (!response.ok) throw new Error(`The desk collector returned HTTP ${response.status}`);
    const body = await response.json();
    if (body.error) throw new Error(`Desk ${name}: ${String(body.error.message).slice(0, 200)}`);
    const result = body.result || {};
    if (result.isError) throw new Error(`Desk ${name}: ${String(result.content?.[0]?.text || 'failed').slice(0, 200)}`);
    if (result.structuredContent) return result.structuredContent;
    const text = result.content?.find(c => c.type === 'text')?.text;
    try { return JSON.parse(text); } catch { return { text }; }
  }
  return { callTool };
}

// Trenches tools (2026-11-11): the collector's trader, token-trail, flow and verification reads, beside the reader so
// core only spreads them. The collector tracks fomo.family traders' wallets: their rows carry handle, followers and
// profile_url (fomo.family/profile/<handle>); other wallets show a shortened address and tracked: false.
const ADDRESS = /^0x[0-9a-fA-F]{40}$/;
const object = (properties = {}, required = []) => ({ type: 'object', properties, required, additionalProperties: false });
const ADDR = { type: 'string', pattern: '^0x[0-9a-fA-F]{40}$' };
const SYMBOL = { type: 'string', maxLength: 42, description: 'A token symbol (FOMO, NVDA) or 0x address' };
const limit = max => ({ type: 'integer', minimum: 1, maximum: max });
const read = { readOnlyHint: true, openWorldHint: false };

export function deskTools(deskMcp) {
  // A stock ticker (NVDA) to its official Robinhood Chain token address through the desk's verified token list.
  const tokenOf = async ({ token, symbol }) => {
    if (token) return token;
    if (!symbol) throw Error('token (0x address) or symbol (NVDA) is required');
    const found = await deskMcp.callTool('search_stock_tokens', { query: String(symbol).trim(), limit: 5 });
    const exact = (found.results || []).find(r => String(r.symbol).toUpperCase() === String(symbol).trim().toUpperCase());
    if (!exact) throw Error(`No official Robinhood Chain token for ${symbol}; pass the 0x address`);
    return exact.token;
  };
  // Any Robinhood Chain token by symbol: the collector's most traded and newly seen tokens first, then the stock list.
  const tokenAddress = async ({ token, symbol }) => {
    const s = String(token || symbol || '').trim();
    if (!s) throw Error('token (0x address) or symbol is required');
    if (ADDRESS.test(s)) return s.toLowerCase();
    for (const view of ['tokens', 'radar']) {
      const hit = ((await deskMcp.callTool('get_market_view', { view, limit: 100 })).rows || []).find(r => String(r.symbol).toUpperCase() === s.toUpperCase());
      if (hit?.token) return hit.token;
    }
    return tokenOf({ symbol: s });
  };
  // A fomo.family handle (with or without @) to its wallet, among the traders the collector ranks.
  const walletOf = async ({ address, handle }) => {
    if (address) return address;
    const h = String(handle || '').trim().replace(/^@/, '').toLowerCase();
    if (!h) throw Error('address (0x) or handle (a fomo.family trader) is required');
    const seen = ((await deskMcp.callTool('get_reference_feed', { limit: 200 })).tape || []).find(r => String(r.handle).toLowerCase() === h);
    if (seen?.wallet) return seen.wallet;
    for (const sort_by of ['last_ts', 'volume', 'realized_pnl']) {
      const hit = ((await deskMcp.callTool('get_top_traders', { sort_by, limit: 200 })).rows || []).find(r => String(r.handle).toLowerCase() === h);
      if (hit) return hit.address;
    }
    throw Error(`No tracked trader @${h} among the collector's ranked wallets; pass the 0x address`);
  };
  const call = (name, kind) => async args => ({ kind, source: 'Robinhood Trenches desk collector', chain: 'robinhood', ...(await deskMcp.callTool(name, args)) });
  // Robinhood Chain swaps from the desk collector's tape, filtered to one token, with the buy/sell split.
  const chainSwaps = async ({ token, symbol, limit = 50, min_usd }) => {
    const filter = token || symbol;
    const tape = await deskMcp.callTool('get_tape', { limit: 200, ...(filter ? { symbol: filter } : {}), ...(Number.isFinite(min_usd) ? { min_usd } : {}) });
    const rows = (tape.rows || []).slice(0, Math.min(Math.max(limit, 1), 200)).map(r => ({ time: r.ts, side: r.side, symbol: r.symbol, token: r.token, usd: r.usd, amount: r.amount, price_usd: r.price_usd, wallet: r.wallet, handle: r.handle ?? null, followers: r.followers ?? null, venue: r.venue, pool_verified: r.pool_verified, canonicality: r.canonicality, tx: r.tx }));
    const sum = s => rows.filter(r => r.side === s).reduce((n, r) => n + (r.usd || 0), 0);
    return { kind: 'chain_swaps', source: 'Robinhood Trenches desk collector (decoded swaps)', chain: 'robinhood', filter: filter || null, observed_at: Math.floor(Date.now() / 1000), rows, buy_usd: sum('buy'), sell_usd: sum('sell'), wallets: new Set(rows.map(r => r.wallet)).size,
      note: `${tape.note || ''} USD values are estimates from observed swaps; buy and sell are the decoded swap direction, not verified purchases.`.trim() };
  };
  // fomo.family traders' trades from the rhtrenches.com public tape, which the collector mirrors with its risk flags.
  const fomoTape = async ({ handle, symbol, token, limit = 50 }) => {
    const address = token || symbol ? await tokenAddress({ token, symbol }) : null, h = handle ? String(handle).trim().replace(/^@/, '').toLowerCase() : null;
    const feed = await deskMcp.callTool('get_reference_feed', { limit: 200, ...(address ? { token: address } : {}) });
    const trades = (feed.tape || []).filter(r => !h || String(r.handle).toLowerCase() === h).map(r => ({ time: r.ts, handle: r.handle ?? null, name: r.display_name ?? null, followers: r.followers ?? null, side: r.side, usd: r.usd ?? null, symbol: r.symbol ?? null, token: r.token, price: r.price ?? null, mcap: r.mcap ?? null, liquidity: r.liquidity ?? null, is_stock: r.is_stock ?? null, new_position: r.new_position ?? null, wallet: r.wallet }));
    const tally = key => [...trades.reduce((m, r) => { const k = r[key]; if (!k) return m; const t = m.get(k) ?? { [key]: k, trades: 0, buy_usd: 0, sell_usd: 0, who: new Set() }; t.trades++; t[r.side === 'sell' ? 'sell_usd' : 'buy_usd'] += r.usd || 0; t.who.add(key === 'handle' ? r.symbol : r.handle); if (key === 'handle') t.followers = r.followers; if (key === 'symbol') t.token = r.token; return m.set(k, t); }, new Map()).values()]
      .map(({ who, ...t }) => ({ ...t, [key === 'handle' ? 'tokens' : 'traders']: who.size })).sort((a, b) => b.buy_usd + b.sell_usd - (a.buy_usd + a.sell_usd)).slice(0, 10);
    return { kind: 'fomo_tape', source: 'rhtrenches.com public tape of fomo.family traders, mirrored by the desk collector', chain: 'robinhood', stale: feed.stale ?? null, age_seconds: feed.age_seconds ?? null, filter: { handle: h, token: address }, observed_at: Math.floor(Date.now() / 1000),
      trades: trades.slice(0, Math.min(Math.max(limit, 1), 200)), most_traded_tokens: tally('symbol'), most_active_traders: tally('handle'), risk_flags: (feed.token_signals || []).slice(0, 20),
      note: `${feed.note || ''} Provider tape and risk flags, labelled as such; a trade's USD is the provider's estimate, and the window is the provider's recent tape, not a day.`.trim() };
  };
  const tools = [
    { name: 'fomo_tape', description: 'What fomo.family traders are buying and selling on Robinhood Chain right now (the rhtrenches.com public tape): each trade with the trader\'s @handle, followers, side, USD, token, price and market cap; the most traded tokens and most active traders in the window; provider risk flags (pool drained, potential honeypot). Filter by @handle or token.', inputSchema: object({ handle: { type: 'string', maxLength: 40 }, symbol: SYMBOL, token: ADDR, limit: limit(200) }), annotations: read, handler: fomoTape },
    { name: 'chain_swaps', description: 'Read recent decoded swaps on Robinhood Chain from the local desk collector, for one token (symbol such as NVDA, or address) or all: time, side, USD estimate, amount, price, wallet and its fomo.family handle when tracked, pool verification, with the buy and sell totals.', inputSchema: object({ symbol: { type: 'string', maxLength: 20 }, token: ADDR, limit: limit(200), min_usd: { type: 'number', minimum: 0 } }), annotations: read, handler: chainSwaps },
    { name: 'trenches_market', description: 'The Robinhood Chain trenches right now: view tokens (most traded tokens with buyers, inflow, outflow and first buyer), flow (tokens a tracked fomo.family lead trader bought and who followed), or radar (newly seen tokens with first buyer and liquidity).', inputSchema: object({ view: { type: 'string', enum: ['tokens', 'flow', 'radar'] }, limit: limit(100) }, ['view']), annotations: read, handler: call('get_market_view', 'trenches_market') },
    { name: 'token_trail', description: 'Who traded one Robinhood Chain token, in order: each buyer and seller (fomo.family handle when tracked) with entries, exits and observed PnL. Give the symbol or 0x address.', inputSchema: object({ symbol: SYMBOL, token: ADDR }), annotations: read, handler: async args => call('get_token_trail', 'token_trail')({ token: await tokenAddress(args) }) },
    { name: 'top_traders', description: 'Robinhood Chain wallets ranked by observed volume, realized PnL, net PnL, fills, win rate or most recent trade, with fomo.family handle, followers and profile link for tracked traders. Observed accounting: PnL covers matched trades only.', inputSchema: object({ sort_by: { type: 'string', enum: ['volume', 'realized_pnl', 'net_pnl', 'fills', 'win_rate', 'last_ts'] }, limit: limit(200) }), annotations: read, handler: call('get_top_traders', 'top_traders') },
    { name: 'trader_record', description: 'One trader\'s observed record on Robinhood Chain, by fomo.family handle (@name) or wallet: fills, volume, realized and unrealized PnL, win rate, open positions and recent closed trades.', inputSchema: object({ handle: { type: 'string', maxLength: 40 }, address: ADDR, limit: limit(100) }), annotations: read, handler: async ({ handle, address, ...rest }) => {
      const record = await call('get_wallet_trading', 'trader_record')({ address: await walletOf({ handle, address }), ...rest });
      // The collector often holds no record of a FOMO wallet; its trades on the public tape still answer (2026-11-11).
      if (!handle) return record;
      const { trades, most_traded_tokens, age_seconds } = await fomoTape({ handle, limit: 20 });
      return { ...record, handle: String(handle).replace(/^@/, ''), fomo_tape: { trades, most_traded_tokens, age_seconds } };
    } },
    { name: 'closed_trades', description: 'Recently closed round trips on Robinhood Chain (buy then sell) with hold time and matched PnL, optionally for one token symbol or address: who made or lost money on a coin.', inputSchema: object({ symbol: SYMBOL, limit: limit(200) }), annotations: read, handler: call('get_closed_positions', 'closed_trades') },
    { name: 'large_trades', description: 'Robinhood Chain swaps of $10,000 or more over a longer window than the live tape, newest first, optionally for one token.', inputSchema: object({ symbol: SYMBOL, limit: limit(200) }), annotations: read, handler: call('get_large_trades', 'large_trades') },
    { name: 'verify_tokens', description: 'Is this Robinhood Chain contract the real ticker? Per address: verified-equity, verified-stablecoin, impersonation-risk or unverified, with evidence (up to 25).', inputSchema: object({ addresses: { type: 'array', minItems: 1, maxItems: 25, items: ADDR } }, ['addresses']), annotations: read, handler: call('verify_tokens', 'verify_tokens') },
    { name: 'token_candles', description: 'Short-window OHLCV candles for any Robinhood Chain token from the swaps the collector holds in memory (often under an hour). Give the symbol or 0x address.', inputSchema: object({ symbol: SYMBOL, token: ADDR, interval: { type: 'string', enum: ['1m', '5m', '15m', '1h'] }, minutes: { type: 'number', minimum: 1, maximum: 1440 } }), annotations: read, handler: async ({ symbol, token, ...rest }) => call('get_token_candles', 'token_candles')({ token: await tokenAddress({ symbol, token }), ...rest }) },
  ];
  return { tools, tokenOf };
}
