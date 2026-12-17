// Trenches tools (2026-11-11): the chat answers questions about Robinhood Chain memecoins and the fomo.family traders the
// desk collector tracks. A trader is found by @handle, a coin by symbol, and swaps keep the trader's handle. Fake
// collector; the real one is checked live.
import test from 'node:test';
import assert from 'node:assert/strict';
import { deskTools } from '../sources/desk-mcp/desk-mcp.mjs';
import { groupOf } from '../core/tool-map.mjs';

const WALLET = '0x' + '1'.repeat(40), COIN = '0x' + '2'.repeat(40), NEW_COIN = '0x' + '3'.repeat(40), FEED_WALLET = '0x' + '5'.repeat(40);
function collector() {
  const calls = [];
  const replies = {
    get_top_traders: ({ sort_by }) => ({ rows: sort_by === 'volume' ? [{ address: WALLET, handle: 'PoorGoat_', followers: 497807 }] : [] }),
    get_reference_feed: () => ({ stale: false, age_seconds: 4, tape: [{ ts: 2, handle: 'ether_monk', display_name: 'monk', followers: 319349, side: 'sell', usd: 400, symbol: 'AI', token: COIN, wallet: FEED_WALLET }, { ts: 1, handle: 'ether_monk', followers: 319349, side: 'buy', usd: 100, symbol: 'CLAUS', token: NEW_COIN, wallet: FEED_WALLET }, { ts: 1, handle: 'unipcs', followers: 463713, side: 'buy', usd: 50, symbol: 'AI', token: COIN, wallet: WALLET }], token_signals: [{ token: NEW_COIN, flags: ['potential honeypot'] }] }),
    get_wallet_trading: ({ address }) => ({ address, fills: 12, realized_pnl: 340.5 }),
    get_market_view: ({ view }) => ({ rows: view === 'tokens' ? [{ token: COIN, symbol: 'FOMO' }] : view === 'radar' ? [{ token: NEW_COIN, symbol: 'ABTC' }] : [] }),
    get_token_trail: ({ token }) => ({ token, rows: [{ handle: 'unipcs', side: 'buy' }] }),
    search_stock_tokens: () => ({ results: [{ symbol: 'NVDA', token: '0x' + '4'.repeat(40) }] }),
    get_tape: () => ({ rows: [{ ts: 1, side: 'buy', symbol: 'FOMO', token: COIN, usd: 500, wallet: WALLET, handle: 'PoorGoat_', followers: 497807 }] }),
  };
  return { calls, deskMcp: { callTool: async (name, args) => { calls.push([name, args]); return replies[name](args); } } };
}
const tool = (deskMcp, name) => deskTools(deskMcp).tools.find(t => t.name === name);

test('a trader is read by fomo.family handle, with or without @, through the collector\'s ranked wallets', async () => {
  const { calls, deskMcp } = collector();
  const record = await tool(deskMcp, 'trader_record').handler({ handle: '@poorgoat_' });
  assert.equal(record.address, WALLET);
  assert.equal(record.kind, 'trader_record');
  assert.deepEqual(calls.filter(([n]) => n === 'get_wallet_trading').map(([, a]) => a.address), [WALLET]);
  await assert.rejects(tool(deskMcp, 'trader_record').handler({ handle: 'nobody' }), /No tracked trader @nobody/);
});

test('a coin is found by symbol among the most traded, then the newly seen tokens, then the official stock list', async () => {
  const { deskMcp } = collector();
  assert.equal((await tool(deskMcp, 'token_trail').handler({ symbol: 'fomo' })).token, COIN);
  assert.equal((await tool(deskMcp, 'token_trail').handler({ symbol: 'ABTC' })).token, NEW_COIN, 'a newly seen token from radar');
  assert.equal((await tool(deskMcp, 'token_trail').handler({ symbol: 'NVDA' })).token, '0x' + '4'.repeat(40), 'a stock token');
});

test('swaps keep the trader\'s fomo.family handle and followers', async () => {
  const { deskMcp } = collector();
  const swaps = await tool(deskMcp, 'chain_swaps').handler({ symbol: 'FOMO' });
  assert.deepEqual([swaps.rows[0].handle, swaps.rows[0].followers, swaps.buy_usd], ['PoorGoat_', 497807, 500]);
});

test('the trenches tools sit in the trenches group; chain_swaps stays on-chain', () => {
  for (const name of ['trenches_market', 'token_trail', 'top_traders', 'trader_record', 'closed_trades', 'large_trades', 'verify_tokens', 'token_candles', 'pumpfun_token', 'pumpfun_board', 'fomo_tape'])
    assert.equal(groupOf(name), 'trenches', name);
  assert.equal(groupOf('chain_swaps'), 'onchain');
});

test('the fomo.family tape: trades by @handle, the most traded tokens and most active traders, and provider risk flags', async () => {
  const { deskMcp } = collector();
  const all = await tool(deskMcp, 'fomo_tape').handler({});
  assert.deepEqual(all.most_traded_tokens.map(t => [t.symbol, t.buy_usd, t.sell_usd, t.traders]), [['AI', 50, 400, 2], ['CLAUS', 100, 0, 1]]);
  assert.deepEqual(all.most_active_traders[0], { handle: 'ether_monk', trades: 2, buy_usd: 100, sell_usd: 400, followers: 319349, tokens: 2 });
  assert.deepEqual(all.risk_flags, [{ token: NEW_COIN, flags: ['potential honeypot'] }]);
  const mine = await tool(deskMcp, 'fomo_tape').handler({ handle: '@Ether_Monk' });
  assert.deepEqual(mine.trades.map(t => t.symbol), ['AI', 'CLAUS']);
});

test('a trader seen only on the fomo.family tape is found there, and the record carries their tape trades', async () => {
  const { calls, deskMcp } = collector();
  const record = await tool(deskMcp, 'trader_record').handler({ handle: 'ether_monk' });
  assert.equal(record.address, FEED_WALLET, 'the wallet comes from the tape');
  assert.equal(calls.some(([n]) => n === 'get_top_traders'), false, 'no ranking scan when the tape knows the handle');
  assert.deepEqual(record.fomo_tape.trades.map(t => t.symbol), ['AI', 'CLAUS']);
});
