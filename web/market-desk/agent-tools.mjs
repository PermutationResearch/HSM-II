// The read-only tool catalogue behind POST /mcp (agent-mcp.mjs).
//
// Every tool returns public on-chain or public-feed data this server already
// serves under /api. Nothing here reads a signed-in participant, a session or
// Robinhood brokerage data: Robinhood's own agentic MCP covers accounts and
// orders, and agents call it directly (ROBINHOOD_AGENT_TOOLS.md). Responses are
// trimmed to the fields an agent needs and bounded by `limit`, because the page
// payloads run to hundreds of kilobytes.
//
// Data sources are injected (`deps`) so the catalogue is testable without a
// chain, and server.mjs wires the same functions its /api routes use.

import { buildCandles, CANDLE_INTERVALS } from './candles.mjs';

const ADDRESS = '^0x[0-9a-fA-F]{40}$';
const SYMBOL_OR_ADDRESS = '^(0x[0-9a-fA-F]{40}|[A-Za-z0-9.\\-]{1,16})$';
// v2/v3 pools are addresses, v4 pools are 32-byte ids.
const POOL = '^(all|0x[0-9a-fA-F]{40}|0x[0-9a-fA-F]{64})$';
const limitSchema = (fallback, maximum) => ({ type: 'integer', minimum: 1, maximum, description: `Rows to return (default ${fallback}, max ${maximum}).` });
const object = (properties = {}, required = []) => ({ type: 'object', properties, required, additionalProperties: false });

/** Fields of a swap fill an agent needs; the stored row carries ~50 more. */
export function compactFill(fill) {
  return {
    id: fill.id, ts: fill.ts, block: fill.block ?? null, tx: fill.tx ?? null, side: fill.side ?? null,
    usd: fill.usd ?? null, amount: fill.amount ?? null, price_usd: fill.price ?? null,
    token: fill.token ?? null, symbol: fill.symbol ?? null, is_stock: Boolean(fill.is_stock),
    quote_symbol: fill.quote_symbol ?? null, wallet: fill.wallet ?? null, venue: fill.venue ?? null,
    pool_id: fill.pool_id ?? null, pool_verified: fill.pool_verified ?? null,
    canonicality: fill.canonicality ?? null, origin: fill.origin ?? null,
  };
}

const SCREENER_FIELDS = ['symbol', 'name', 'token', 'identity_status', 'display_price_usd', 'display_price_kind', 'display_price_unit',
  'reference_quote', 'oracle_usd', 'oracle_stale', 'trade_price_usd', 'trade_vs_oracle_pct', 'quote_move_5m_pct', 'quote_move_15m_pct',
  'quote_move_60m_pct', 'quote_volatility_1m_pct', 'momentum_60m_pct', 'observed_volume_usd', 'buy_usd', 'sell_usd', 'net_usd',
  'observed_trades', 'buyers', 'activity_events_1h'];
const pick = (row, fields) => Object.fromEntries(fields.map((field) => [field, row[field] ?? null]));
const matches = (value, query) => String(value ?? '').toLowerCase() === String(query).toLowerCase();
const limited = (rows, limit, fallback) => rows.slice(0, limit ?? fallback);

/** Resolves symbols or addresses against the official stock rows. */
function resolveStocks(rows, wanted) {
  const found = [], notFound = [];
  for (const key of wanted) {
    const row = rows.find((candidate) => matches(candidate.token, key) || matches(candidate.symbol, key));
    if (row) { if (!found.includes(row)) found.push(row); } else notFound.push(key);
  }
  return { found, notFound };
}

const STOCK_NOTE = 'Official Robinhood stock tokens on Robinhood Chain (chain 4663), admitted only by an exact match in Robinhood\'s /rhj/assets directory. Prices are per token; a token may represent a multiple of a share (see the multiplier fields).';
const CANDLE_BASIS = 'One pool per series (pool_id; see pools for the others), because a token\'s pools can trade at very different prices. Candles use only swaps against the configured USD anchor (USDG) or the wrapped native coin (WETH), priced in that same swap or one hop from USD. Swaps against other tokens take their USD value from that token\'s own, often thin, pool and are counted in excluded_fills instead.';
const OBSERVED_NOTE = 'Observed on-chain swaps. Few legs are settlement-verified, so USD values are observed estimates, not verified spending; a missing value is null, never zero.';

export function buildAgentTools(deps) {
  const now = deps.now ?? (() => Math.floor(Date.now() / 1000));
  const stockRows = () => deps.stocks().rows ?? [];
  const candleEligible = (fill) => (fill.priced === 'anchor' || fill.priced === 'direct')
    && deps.candleQuoteTokens().has(String(fill.quote_token ?? '').toLowerCase());
  const tools = [
    {
      name: 'get_research_report', title: 'Public paper research report',
      description: 'Read the deliberately exported aggregate paper-research report, including coverage, candidate rule and simulated costs. Does not access private journals or execute a research run.',
      inputSchema: object(),
      handler: () => deps.researchReport?.() ?? { status: 'unavailable', reason: 'No public research report has been exported.' },
    },
    {
      name: 'check_research_data', title: 'Research data coverage',
      description: 'Read coverage and unavailable features from the latest explicitly exported public research report; does not inspect the private journal.',
      inputSchema: object(),
      handler: () => { const r = deps.researchReport?.(); return r?.coverage ? { status: r.status, symbol: r.symbol, interval: r.interval, coverage: r.coverage, features: r.feature_coverage } : { status: 'unavailable' }; },
    },
    {
      name: 'find_research_rules', title: 'Find exported research signals',
      description: 'List up to ten candidate signals already calculated in the exported paper-research report, with training and holdout summaries; does not start a run.',
      inputSchema: object({ limit: limitSchema(10, 10) }),
      handler: ({ limit = 10 }) => { const r = deps.researchReport?.(); return r?.coverage ? { status: r.status, symbol: r.symbol, results: (r.catalog ?? []).slice(0, limit), note: r.method.limitations } : { status: 'unavailable', results: [] }; },
    },
    {
      name: 'get_research_heuristics', title: 'Read research heuristics',
      description: 'Return the selected exported rule and its evidence, forward monitoring state and baseline; no new backtest is performed.',
      inputSchema: object(),
      handler: () => { const r = deps.researchReport?.(); return r?.coverage ? { status: r.status, symbol: r.symbol, selection: r.selection, baseline: r.baseline, forward: r.forward } : { status: 'unavailable' }; },
    },
    {
      name: 'score_research_rule', title: 'Read a scored candidate',
      description: 'Return a candidate score already computed in the exported report by its numeric ID; it cannot evaluate arbitrary rules or access private data.',
      inputSchema: object({ id: { type: 'integer', minimum: 0, maximum: 100, description: 'Candidate ID from find_research_rules; omit to use the selected candidate.' } }),
      handler: ({ id }) => { const r = deps.researchReport?.(); if (!r?.coverage) return { status: 'unavailable' }; const c = id === undefined ? r.selection : (r.catalog ?? []).find(item => item.id === id); return c ? { status: r.status, symbol: r.symbol, candidate: c, note: r.method.limitations } : { status: 'not_found', candidate: null }; },
    },
    {
      name: 'get_chain_status', title: 'Chain and ingestion status',
      description: 'Robinhood Chain head, ingestion lag, capture coverage, finality watermarks and data-source health. Call first to judge how fresh every other answer is.',
      inputSchema: object(),
      handler: () => deps.status(),
    },
    {
      name: 'search_stock_tokens', title: 'Search stock tokens',
      description: 'Find official Robinhood stock tokens by ticker or company name (partial match). Returns ticker, name and token address.',
      inputSchema: object({ query: { type: 'string', maxLength: 40, description: 'Ticker or part of a company name, e.g. "NVDA" or "tesla".' }, limit: limitSchema(20, 50) }, ['query']),
      handler: ({ query, limit }) => {
        const q = query.trim().toLowerCase();
        const rows = stockRows().filter((row) => String(row.symbol).toLowerCase().startsWith(q) || String(row.name ?? '').toLowerCase().includes(q));
        return { query, results: limited(rows, limit, 20).map((row) => pick(row, ['symbol', 'name', 'token', 'identity_status', 'display_price_usd'])), note: STOCK_NOTE };
      },
    },
    {
      name: 'get_stock_token_screener', title: 'Stock-token screener',
      description: 'Ranked list of official stock tokens with price (Robinhood quote, Chainlink oracle, last on-chain trade), quote moves, volatility and observed on-chain flow.',
      inputSchema: object({
        sort_by: { type: 'string', enum: ['observed_volume_usd', 'net_usd', 'buy_usd', 'sell_usd', 'quote_move_60m_pct', 'quote_move_15m_pct', 'quote_volatility_1m_pct', 'trade_vs_oracle_pct', 'activity_events_1h'], description: 'Column to rank by (default observed_volume_usd).' },
        ascending: { type: 'boolean', description: 'Rank smallest first (default false).' },
        limit: limitSchema(50, 200),
      }),
      handler: ({ sort_by = 'observed_volume_usd', ascending = false, limit }) => {
        const payload = deps.stocks();
        const value = (row) => (typeof row[sort_by] === 'number' && Number.isFinite(row[sort_by]) ? row[sort_by] : null);
        // Rows without the measurement sort last in either direction.
        const rows = [...(payload.rows ?? [])].sort((a, b) => {
          const left = value(a), right = value(b);
          if (left === null || right === null) return (left === null) - (right === null);
          return ascending ? left - right : right - left;
        });
        return { generated_at: payload.generated_at, sort_by, ascending, total: rows.length, rows: limited(rows, limit, 50).map((row) => pick(row, SCREENER_FIELDS)),
          quote_coverage: payload.quote_coverage ?? null, note: STOCK_NOTE };
      },
    },
    {
      name: 'get_stock_token_quotes', title: 'Stock-token quotes and details',
      description: 'Full detail for up to 20 stock tokens: Robinhood reference quote, Chainlink oracle and multiplier, last on-chain trade, quote-based momentum and volatility, pools and observed flow.',
      inputSchema: object({ symbols: { type: 'array', minItems: 1, maxItems: 20, items: { type: 'string', pattern: SYMBOL_OR_ADDRESS }, description: 'Tickers or token addresses.' } }, ['symbols']),
      handler: ({ symbols }) => {
        const payload = deps.stocks();
        const { found, notFound } = resolveStocks(payload.rows ?? [], symbols);
        return { generated_at: payload.generated_at, rows: found, not_found: notFound, note: STOCK_NOTE };
      },
    },
    {
      name: 'get_stock_token_candles', title: 'Stock-token OHLCV candles',
      description: 'OHLCV candles for one stock token from observed on-chain swaps over the last 24 h at most. Price is USD per token (usd / amount of each swap). Intervals with no priced swap have no candle.',
      inputSchema: object({
        symbol: { type: 'string', pattern: SYMBOL_OR_ADDRESS, description: 'Ticker or token address.' },
        interval: { type: 'string', enum: Object.keys(CANDLE_INTERVALS), description: 'Candle width (default 5m).' },
        hours: { type: 'number', minimum: 0.1, maximum: 24, description: 'Look-back in hours (default 2, max 24).' },
        pool: { type: 'string', pattern: POOL, description: 'Pool id or address from `pools`, or "all" to mix pools (default: the pool with the most USD volume).' },
      }, ['symbol']),
      handler: ({ symbol, interval = '5m', hours = 2, pool }) => {
        const { found } = resolveStocks(stockRows(), [symbol]);
        if (!found.length) throw new Error(`${symbol} is not an official stock token`);
        const row = found[0], until = now();
        const result = buildCandles(deps.stockFills(), { token: row.token, intervalSeconds: CANDLE_INTERVALS[interval], since: until - Math.round(hours * 3600), until, include: candleEligible, pool: pool?.toLowerCase() });
        return { symbol: row.symbol, token: row.token, interval, since: until - Math.round(hours * 3600), until, ...result,
          price_kind: 'observed_dex_trade_usd_per_token', price_basis: CANDLE_BASIS, window_note: 'The in-memory stock-flow window holds up to 24 h since the server started.', note: OBSERVED_NOTE };
      },
    },
    {
      name: 'get_stock_token_tape', title: 'Stock-token tape',
      description: 'Recent stock-token activity rows (swaps, receipts, mints, burns) with evidence labels. source "local" is this server\'s own decoding; "reference" is the rhtrenches.com public feed, provider-labelled.',
      inputSchema: object({ source: { type: 'string', enum: ['local', 'reference'] }, symbol: { type: 'string', pattern: SYMBOL_OR_ADDRESS }, limit: limitSchema(50, 200) }),
      handler: async ({ source = 'local', symbol, limit }) => {
        const payload = await deps.stockTape(source);
        const rows = (payload.rows ?? []).filter((row) => !symbol || matches(row.symbol, symbol) || matches(row.token, symbol));
        return { source: payload.source, source_name: payload.source_name, stale: payload.stale, generated_at: payload.generated_at, total_rows: rows.length, rows: limited(rows, limit, 50), note: payload.note ?? null };
      },
    },
    {
      name: 'get_stock_token_flow', title: 'Stock-token money flow',
      description: 'Observed money flow into and out of stock tokens: totals, live 5m/15m/1h net, per-stock rows, top wallets in and out, and mint/burn issuance.',
      inputSchema: object({ hours: { type: 'number', minimum: 0.1, maximum: 24, description: 'Window in hours (default 1).' }, symbols: { type: 'array', maxItems: 20, items: { type: 'string', pattern: SYMBOL_OR_ADDRESS } }, limit: limitSchema(30, 200) }),
      handler: ({ hours = 1, symbols, limit }) => {
        const flow = deps.stockFlow(hours);
        const wanted = (row) => !symbols?.length || symbols.some((key) => matches(row.symbol, key) || matches(row.token, key));
        return { generated_at: flow.generated_at, window: flow.window, totals: flow.totals, live: flow.live,
          stocks: limited((flow.stocks ?? []).filter(wanted), limit, 30), top_observed_in: limited(flow.top_observed_in ?? [], limit, 10),
          top_observed_out: limited(flow.top_observed_out ?? [], limit, 10), issuance: (flow.issuance ?? []).filter(wanted),
          note: [flow.note, OBSERVED_NOTE].filter(Boolean).join(' ') };
      },
    },
    {
      name: 'get_stock_token_pulse', title: 'Stock-token pulse',
      description: 'Every observed stock-token event (swaps, transfers, mints, burns) bucketed over time, per stock and per mechanism.',
      inputSchema: object({ hours: { type: 'number', minimum: 0.1, maximum: 24, description: 'Window in hours (default 1).' } }),
      handler: ({ hours = 1 }) => deps.stockPulse(hours),
    },
    {
      name: 'get_tape', title: 'Live swap tape',
      description: 'Most recent decoded swaps on Robinhood Chain (all tokens), newest first, with USD value, price, wallet, pool and canonicality (unconfirmed, safe, finalized).',
      inputSchema: object({ limit: limitSchema(50, 200), min_usd: { type: 'number', minimum: 0 }, symbol: { type: 'string', pattern: SYMBOL_OR_ADDRESS }, stocks_only: { type: 'boolean' } }),
      handler: ({ limit, min_usd, symbol, stocks_only }) => {
        const rows = deps.tape().filter((fill) => (min_usd === undefined || (fill.usd ?? -1) >= min_usd)
          && (!symbol || matches(fill.symbol, symbol) || matches(fill.token, symbol)) && (!stocks_only || fill.is_stock));
        return { rows: limited(rows, limit, 50).map(compactFill), note: OBSERVED_NOTE };
      },
    },
    {
      name: 'get_large_trades', title: 'Large trades',
      description: 'Swaps of $10,000 or more over a longer window than the live tape, newest first.',
      inputSchema: object({ limit: limitSchema(50, 200), symbol: { type: 'string', pattern: SYMBOL_OR_ADDRESS } }),
      handler: ({ limit, symbol }) => ({ rows: limited(deps.large().filter((fill) => !symbol || matches(fill.symbol, symbol) || matches(fill.token, symbol)), limit, 50).map(compactFill) }),
    },
    {
      name: 'get_token_candles', title: 'Token OHLCV candles (any token)',
      description: 'OHLCV candles for any Robinhood Chain token from the most recent swaps this server holds in memory (the last ~50,000 swaps across all tokens, often well under an hour). For stock tokens prefer get_stock_token_candles, which covers 24 h.',
      inputSchema: object({ token: { type: 'string', pattern: ADDRESS }, interval: { type: 'string', enum: Object.keys(CANDLE_INTERVALS) }, minutes: { type: 'number', minimum: 1, maximum: 1440 },
        pool: { type: 'string', pattern: POOL, description: 'Pool id or address from `pools`, or "all" (default: the pool with the most USD volume).' } }, ['token']),
      handler: ({ token, interval = '1m', minutes = 60, pool }) => {
        const until = now();
        const result = buildCandles(deps.accountingFills(), { token, intervalSeconds: CANDLE_INTERVALS[interval], since: until - Math.round(minutes * 60), until, include: candleEligible, pool: pool?.toLowerCase() });
        return { token: token.toLowerCase(), interval, since: until - Math.round(minutes * 60), until, ...result, price_kind: 'observed_dex_trade_usd_per_token', price_basis: CANDLE_BASIS, note: OBSERVED_NOTE };
      },
    },
    {
      name: 'get_token_trail', title: 'Token trail',
      description: 'The trading trail of one token: its buyers and sellers in order, with entries, exits and observed PnL.',
      inputSchema: object({ token: { type: 'string', pattern: ADDRESS } }, ['token']),
      handler: ({ token }) => deps.tokenTrail(token.toLowerCase()),
    },
    {
      name: 'get_market_view', title: 'Token boards',
      description: '"tokens": most-traded tokens with buyers, inflow and outflow. "flow": tokens a tracked lead wallet bought and who followed. "radar": newly seen tokens with first buyer and liquidity.',
      inputSchema: object({ view: { type: 'string', enum: ['tokens', 'flow', 'radar'] }, limit: limitSchema(30, 100) }, ['view']),
      handler: ({ view, limit }) => ({ view, rows: limited(deps.liveView(view) ?? [], limit, 30) }),
    },
    {
      name: 'get_tape_observation', title: 'Tape aggregates over a range',
      description: 'Aggregated swap activity over 2m, 12m, 1h or 24h from the durable capture: buckets, counts and USD, with optional side, size and market-cap filters.',
      inputSchema: object({
        range: { type: 'string', enum: ['2m', '12m', '1h', '24h'] }, side: { type: 'string', enum: ['all', 'buy', 'sell'] }, stocks_only: { type: 'boolean' },
        min_usd: { type: 'number', minimum: 0 }, max_usd: { type: 'number', minimum: 0 }, min_mcap: { type: 'number', minimum: 0 },
        filter: { type: 'string', maxLength: 80, description: 'Symbol or text filter.' },
      }),
      handler: ({ range = '1h', side = 'all', stocks_only = false, min_usd = null, max_usd = null, min_mcap = null, filter = '' }) =>
        deps.observation({ range, side, stocks: stocks_only, clean: false, filter, minUsd: min_usd, maxUsd: max_usd, minMcap: min_mcap }),
    },
    {
      name: 'get_wallet_holdings', title: 'Wallet holdings',
      description: 'Stock-token and platform-token balances of any Robinhood Chain wallet, read with balanceOf at the head block, valued at each stock token\'s Robinhood quote midpoint where one exists. Public chain data; the address is not tied to any account here.',
      inputSchema: object({ address: { type: 'string', pattern: ADDRESS } }, ['address']),
      handler: async ({ address }) => {
        const balances = await deps.holdings(address.toLowerCase());
        let total = 0, valued = 0;
        const assets = (balances.assets ?? []).map((asset) => {
          const price = deps.quoteFor(asset.token);
          const value = typeof price === 'number' && Number.isFinite(price) ? asset.balance * price : null;
          if (value !== null) { total += value; valued += 1; }
          return { ...asset, price_usd: value === null ? null : price, value_usd: value };
        });
        return { wallet: balances.wallet, probe: balances.probe, as_of: balances.as_of, checked: balances.checked, errors: balances.errors, assets,
          valued_assets: valued, unvalued_assets: assets.length - valued, total_valued_usd: valued ? total : null,
          note: 'Balances cover the platform token, watched assets and every official stock token only. Values use the Robinhood quote midpoint per token; an asset without a quote has value_usd null and is not in the total.' };
      },
    },
    {
      name: 'get_wallet_trading', title: 'Wallet trading record',
      description: 'Observed trading record of one wallet on Robinhood Chain: fills, volume, realized and unrealized PnL, win rate, open positions and recent closed trades.',
      inputSchema: object({ address: { type: 'string', pattern: ADDRESS }, limit: limitSchema(20, 100) }, ['address']),
      handler: ({ address, limit }) => {
        const accounting = deps.accounting();
        const trader = (accounting.traders ?? []).find((row) => matches(row.address, address)) ?? null;
        const closed = (accounting.closed ?? []).filter((row) => matches(row.wallet, address));
        return { address: address.toLowerCase(), found: Boolean(trader), trader, closed_trades: limited(closed, limit, 20),
          note: 'FIFO accounting of swaps this server observed. Opening inventory, transfers and gas before observation are unknown, so PnL is partial by design (see accounting_basis and economics_complete).' };
      },
    },
    {
      name: 'get_top_traders', title: 'Top traders',
      description: 'Wallets ranked by observed volume, realized PnL, net PnL, fills or win rate.',
      inputSchema: object({ sort_by: { type: 'string', enum: ['volume', 'realized_pnl', 'net_pnl', 'fills', 'win_rate', 'last_ts'] }, limit: limitSchema(25, 200) }),
      handler: ({ sort_by = 'volume', limit }) => {
        const number = (row) => (typeof row[sort_by] === 'number' && Number.isFinite(row[sort_by]) ? row[sort_by] : -Infinity);
        const rows = [...(deps.accounting().traders ?? [])].sort((a, b) => number(b) - number(a));
        return { sort_by, rows: limited(rows, limit, 25), note: 'Observed-swap accounting; partial by design.' };
      },
    },
    {
      name: 'get_closed_positions', title: 'Closed positions',
      description: 'Recently closed round trips (buy then sell) with hold time and matched PnL, optionally for one token.',
      inputSchema: object({ symbol: { type: 'string', pattern: SYMBOL_OR_ADDRESS }, limit: limitSchema(30, 200) }),
      handler: ({ symbol, limit }) => ({ rows: limited((deps.accounting().closed ?? []).filter((row) => !symbol || matches(row.symbol, symbol) || matches(row.token, symbol)), limit, 30) }),
    },
    {
      name: 'verify_tokens', title: 'Verify token contracts',
      description: 'Is this contract the real ticker? Verdict per address: verified-equity, verified-stablecoin, impersonation-risk or unverified, with evidence. Up to 25 addresses.',
      inputSchema: object({ addresses: { type: 'array', minItems: 1, maxItems: 25, items: { type: 'string', pattern: ADDRESS } } }, ['addresses']),
      handler: async ({ addresses }) => {
        const results = {};
        for (const address of [...new Set(addresses.map((a) => a.toLowerCase()))]) results[address] = await deps.verify(address);
        return { results };
      },
    },
    {
      name: 'get_pools', title: 'Reviewed pools',
      description: 'Liquidity pools observed on reviewed Uniswap v2, v3 and v4 deployments, with the proof that admitted each.',
      inputSchema: object({ protocol: { type: 'string', enum: ['v2', 'v3', 'v4'] }, limit: limitSchema(100, 1000) }),
      handler: ({ protocol, limit }) => {
        const payload = deps.pools();
        const pools = (payload.pools ?? []).filter((pool) => !protocol || pool.protocol === protocol);
        return { schema: payload.schema, scope: payload.scope, total: pools.length, pools: limited(pools, limit, 100), coverage: payload.coverage };
      },
    },
    {
      name: 'get_market_snapshot', title: 'Market snapshot',
      description: 'The block-consistent contract-read snapshot (block number, hash, confirmation) that prices and balances refer to.',
      inputSchema: object(),
      handler: () => deps.marketSnapshot(),
    },
    {
      name: 'get_reference_feed', title: 'Reference feed (rhtrenches.com)',
      description: 'The rhtrenches.com public tape and its per-token risk flags (for example "pool drained", "potential honeypot"). Without a token, returns only flagged tokens. Provider assessments, labelled as such; not independent local proof.',
      inputSchema: object({ limit: limitSchema(50, 200), token: { type: 'string', pattern: ADDRESS } }),
      handler: async ({ limit, token }) => {
        const feed = await deps.referenceTape();
        const tape = (feed.tape ?? []).filter((row) => !token || matches(row.token, token));
        // token_signals is a list of { token, symbol, flags, source, ... }. Unfiltered, only flagged tokens are returned.
        const signals = (Array.isArray(feed.token_signals) ? feed.token_signals : [])
          .filter((signal) => (token ? matches(signal.token, token) : (signal.flags ?? []).length > 0));
        return { source: feed.source, stale: feed.stale, age_seconds: feed.age_seconds, tape: limited(tape, limit, 50),
          token_signals: limited(signals, limit, 50), accounting_eligible: false,
          note: 'Provider data from rhtrenches.com. Its labels and USD values are the provider\'s, not verified by this server.' };
      },
    },
    {
      name: 'get_hyperliquid_large_fills', title: 'Hyperliquid large fills',
      description: 'Hyperliquid fills of $10,000 or more from the last 15 minutes, with the position effect (open, add, reduce, close, flip) from Hyperliquid\'s own fill record.',
      inputSchema: object({ limit: limitSchema(50, 400), coin: { type: 'string', maxLength: 32 } }),
      handler: async ({ limit, coin }) => {
        const tape = await deps.hyperliquidTape();
        const rows = (tape.rows ?? []).filter((row) => !coin || matches(row.coin, coin));
        return { source: tape.source, state: tape.state, latest_fill_ms: tape.latest_fill_ms, rows: limited(rows, limit, 50) };
      },
    },
    {
      name: 'get_hyperliquid_books', title: 'Hyperliquid tracked books',
      description: 'Position books and recent book events of tracked large Hyperliquid wallets (from hyperliquidated.dev).',
      inputSchema: object(),
      handler: () => deps.hyperliquidOverview(),
    },
    {
      name: 'get_hyperliquid_forecast', title: 'Hyperliquid bull/bear list',
      description: 'The day\'s bullish and bearish Hyperliquid pairs with scores, scraped from a public forecast page. Third-party opinion, not a signal from this server.',
      inputSchema: object(),
      handler: () => deps.forecast(),
    },
  ];
  return tools;
}
