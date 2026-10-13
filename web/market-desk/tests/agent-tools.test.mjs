import assert from 'node:assert/strict';
import { buildAgentTools, compactFill } from '../agent-tools.mjs';
import { handleMcpMessage } from '../agent-mcp.mjs';

const aapl = '0x' + 'a'.repeat(40), nvda = '0x' + 'b'.repeat(40), meme = '0x' + 'c'.repeat(40), wallet = '0x' + 'd'.repeat(40);
const clock = 1_800_000_000;
const stockRow = (symbol, token, over = {}) => ({ symbol, token, name: `${symbol} Inc`, identity_status: 'official', display_price_usd: 100, observed_volume_usd: null, secret_internal: 'x', ...over });
const usdg = '0x' + '5'.repeat(40), weth = '0x' + '6'.repeat(40), thin = '0x' + '7'.repeat(40);
const tapeFill = (id, over = {}) => ({ id, ts: clock - 10, block: 1, tx: '0x' + '1'.repeat(64), side: 'buy', usd: 50, amount: 2, price: 25, token: meme, symbol: 'MEME', is_stock: 0, wallet, handle: 'h', display_name: 'n', payload_extra: 'y', priced: 'direct', quote_token: weth, ...over });
const calls = [];
const deps = {
  now: () => clock,
  status: () => ({ head: 42 }),
  stocks: () => ({ generated_at: clock, rows: [
    stockRow('AAPL', aapl, { observed_volume_usd: 500, net_usd: -5 }),
    stockRow('NVDA', nvda, { observed_volume_usd: 900, net_usd: 20 }),
    stockRow('TSLA', '0x' + 'e'.repeat(40), { name: 'Tesla' }),
  ], quote_coverage: { available: 3 } }),
  stockFills: () => [
    { id: '1', ts: clock - 100, token: aapl, side: 'buy', usd: 200, amount: 2, priced: 'anchor', quote_token: usdg },
    { id: '2', ts: clock - 50, token: aapl, side: 'sell', usd: 105, amount: 1, priced: 'direct', quote_token: weth },
    // Priced through a thin memecoin pool: a nonsense $9,000 per token must not become a candle high.
    { id: '3', ts: clock - 40, token: aapl, side: 'buy', usd: 9000, amount: 1, priced: 'direct', quote_token: thin },
  ],
  accountingFills: () => [tapeFill('m1', { ts: clock - 30, usd: 10, amount: 100 }), tapeFill('m2', { ts: clock - 20, usd: 10, amount: 1, priced: 'derived' })],
  candleQuoteTokens: () => new Set([usdg, weth]),
  stockTape: async (source) => ({ source, source_name: source, stale: false, rows: [{ symbol: 'AAPL', token: aapl }, { symbol: 'NVDA', token: nvda }] }),
  stockFlow: (hours) => ({ window: { hours }, totals: {}, live: {}, stocks: [{ symbol: 'AAPL', token: aapl }, { symbol: 'NVDA', token: nvda }], top_observed_in: [], top_observed_out: [], issuance: [], note: 'flow' }),
  stockPulse: (hours) => ({ hours }),
  tape: () => [tapeFill('t1', { usd: 5 }), tapeFill('t2', { usd: 500, is_stock: 1, symbol: 'AAPL', token: aapl })],
  large: () => [tapeFill('l1')],
  observation: async (options) => { calls.push(options); return { ok: true }; },
  accounting: () => ({
    traders: [{ address: wallet, volume: 10, realized_pnl: null }, { address: meme, volume: 99, realized_pnl: 5 }],
    closed: [{ wallet, symbol: 'MEME', token: meme }, { wallet: meme, symbol: 'AAPL', token: aapl }],
  }),
  tokenTrail: (token) => ({ token }),
  liveView: (view) => [{ view }],
  pools: () => ({ schema: 'verified-pools/v1', pools: [{ protocol: 'v3' }, { protocol: 'v4' }] }),
  marketSnapshot: () => ({ snapshot: {} }),
  verify: async (address) => ({ address, verdict: 'unverified' }),
  holdings: async (address) => ({ wallet: address, probe: 'live', checked: 3, errors: 0, as_of: clock, assets: [
    { token: aapl, symbol: 'AAPL', kind: 'stock', balance: 2 },
    { token: meme, symbol: 'MEME', kind: 'watched', balance: 1000 },
  ] }),
  quoteFor: (token) => (token === aapl ? 150 : null),
  // The live feed's shape: token_signals is a list, one entry per token.
  referenceTape: async () => ({ source: { name: 'rhtrenches.com' }, tape: [{ token: meme }, { token: aapl }], token_signals: [
    { token: meme, symbol: 'MEME', flags: ['potential honeypot'] }, { token: aapl, symbol: 'AAPL', flags: [] }] }),
  hyperliquidTape: async () => ({ source: 'hl', rows: [{ coin: 'BTC' }, { coin: 'ETH' }] }),
  hyperliquidOverview: async () => ({ books: {} }),
  forecast: async () => ({ bullish: [] }),
};
const tools = buildAgentTools(deps);
const server = { tools, serverInfo: { name: 'rhtrenches', version: 't' } };
const call = async (name, args = {}) => {
  const reply = await handleMcpMessage({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name, arguments: args } }, server);
  assert.ok(reply.result, `${name}: ${JSON.stringify(reply.error)}`);
  assert.equal(reply.result.isError, false, `${name}: ${reply.result.content[0].text}`);
  return reply.result.structuredContent;
};

// 1. the catalogue: unique names, object schemas, and nothing that reads sessions or places orders
{
  const names = tools.map(t => t.name);
  assert.equal(new Set(names).size, names.length);
  for (const tool of tools) {
    assert.equal(tool.inputSchema.type, 'object', tool.name);
    assert.ok(tool.description.length > 20, tool.name);
    assert.doesNotMatch(tool.name, /place|cancel|order|account|session|login|sign/, `${tool.name} must stay read-only public data`);
  }
  assert.ok(!('walletBalancesForSession' in deps) && !Object.keys(deps).some(key => /session|participant|cookie/i.test(key)), 'no session-backed source is wired');
}

// 2. every tool answers through the MCP path with its minimal arguments
{
  const minimal = { search_stock_tokens: { query: 'a' }, get_stock_token_quotes: { symbols: ['AAPL'] }, get_stock_token_candles: { symbol: 'AAPL' },
    get_token_candles: { token: meme }, get_token_trail: { token: meme }, get_market_view: { view: 'radar' }, get_wallet_holdings: { address: wallet },
    get_wallet_trading: { address: wallet }, verify_tokens: { addresses: [meme] } };
  for (const tool of tools) await call(tool.name, minimal[tool.name] ?? {});
}

// 3. stock lookups resolve tickers and addresses, report misses, and search by name
{
  const quotes = await call('get_stock_token_quotes', { symbols: ['aapl', nvda, 'NOPE'] });
  assert.deepEqual(quotes.rows.map(r => r.symbol), ['AAPL', 'NVDA']);
  assert.deepEqual(quotes.not_found, ['NOPE']);
  assert.deepEqual((await call('search_stock_tokens', { query: 'tesla' })).results.map(r => r.symbol), ['TSLA']);
}

// 4. the screener ranks by the chosen column with unmeasured rows last, and trims fields
{
  const down = await call('get_stock_token_screener', {});
  assert.deepEqual(down.rows.map(r => r.symbol), ['NVDA', 'AAPL', 'TSLA'], 'a missing measurement sorts last, never as zero');
  const up = await call('get_stock_token_screener', { ascending: true });
  assert.deepEqual(up.rows.map(r => r.symbol), ['AAPL', 'NVDA', 'TSLA']);
  assert.ok(!('secret_internal' in down.rows[0]), 'screener rows carry only the listed fields');
}

// 5. candles come from the injected fills, labelled as observed per-token trade prices
{
  const candles = await call('get_stock_token_candles', { symbol: 'AAPL', interval: '5m', hours: 1 });
  assert.equal(candles.token, aapl);
  assert.equal(candles.price_kind, 'observed_dex_trade_usd_per_token');
  assert.match(candles.note, /observed estimates/);
  assert.deepEqual(candles.candles.map(c => [c.open, c.high, c.close, c.trades]), [[100, 105, 105, 2]], 'the thin-pool swap is not a candle high');
  assert.equal(candles.excluded_fills, 1);
  assert.match(candles.price_basis, /USDG.*WETH/);
  const anyToken = await call('get_token_candles', { token: meme });
  assert.deepEqual([anyToken.priced_fills, anyToken.excluded_fills], [1, 1], 'a two-hop derived price is excluded too');
  const reply = await handleMcpMessage({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name: 'get_stock_token_candles', arguments: { symbol: 'NOPE' } } }, server);
  assert.equal(reply.result.isError, true);
  assert.match(reply.result.content[0].text, /not an official stock token/);
}

// 6. holdings are valued only where a quote exists; unquoted assets stay out of the total
{
  const holdings = await call('get_wallet_holdings', { address: wallet.toUpperCase().replace('0X', '0x') });
  assert.equal(holdings.wallet, wallet, 'addresses are normalised before the balance read');
  assert.deepEqual(holdings.assets.map(a => [a.symbol, a.value_usd]), [['AAPL', 300], ['MEME', null]]);
  assert.equal(holdings.total_valued_usd, 300);
  assert.equal(holdings.unvalued_assets, 1);
}

// 7. filters and limits: tape, trading record, flow, pools, reference signals, Hyperliquid
{
  assert.deepEqual((await call('get_tape', { min_usd: 100 })).rows.map(r => r.id), ['t2']);
  assert.deepEqual((await call('get_tape', { stocks_only: true })).rows.map(r => r.symbol), ['AAPL']);
  assert.deepEqual((await call('get_tape', { limit: 1 })).rows.length, 1);
  assert.ok(!('payload_extra' in (await call('get_large_trades')).rows[0]), 'fills are compacted');
  const record = await call('get_wallet_trading', { address: wallet });
  assert.equal(record.found, true);
  assert.deepEqual(record.closed_trades.map(r => r.symbol), ['MEME']);
  assert.deepEqual((await call('get_top_traders', { sort_by: 'realized_pnl' })).rows.map(r => r.address), [meme, wallet], 'null PnL ranks last');
  assert.deepEqual((await call('get_stock_token_flow', { symbols: ['NVDA'] })).stocks.map(r => r.symbol), ['NVDA']);
  assert.equal((await call('get_pools', { protocol: 'v4' })).total, 1);
  const feed = await call('get_reference_feed', { token: meme });
  assert.deepEqual(feed.token_signals.map(s => s.flags), [['potential honeypot']]);
  assert.deepEqual((await call('get_reference_feed', {})).token_signals.map(s => s.symbol), ['MEME'], 'unfiltered: flagged tokens only');
  assert.deepEqual((await call('get_reference_feed', { token: aapl })).token_signals.map(s => s.symbol), ['AAPL'], 'a named token is returned even unflagged');
  assert.equal(feed.accounting_eligible, false, 'provider data is never accounting evidence');
  assert.deepEqual((await call('get_hyperliquid_large_fills', { coin: 'eth' })).rows, [{ coin: 'ETH' }]);
  await call('get_tape_observation', { range: '24h', stocks_only: true, min_usd: 5 });
  assert.deepEqual(calls.at(-1), { range: '24h', side: 'all', stocks: true, clean: false, filter: '', minUsd: 5, maxUsd: null, minMcap: null });
}

assert.deepEqual(Object.keys(compactFill(tapeFill('x'))).sort(), ['amount', 'block', 'canonicality', 'id', 'is_stock', 'origin', 'pool_id', 'pool_verified', 'price_usd', 'quote_symbol', 'side', 'symbol', 'token', 'ts', 'tx', 'usd', 'venue', 'wallet']);
console.log(`agent tools: ${tools.length} read-only tools answer over MCP; lookups, ranking, candles, valuation and filters passed`);
