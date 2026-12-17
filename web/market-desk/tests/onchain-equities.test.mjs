// On-chain and equities sources with their HTTP faked: Robinhood Chain transfers and window holders over the RPC,
// the desk collector client, Solana with a rate-limited holder call, Dexscreener, DefiLlama, Nasdaq earnings and
// THELMA panels.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createRobinhoodChain, decodeString } from '../../research/sources/robinhood-chain/robinhood-chain.mjs';
import { createDeskMcp } from '../../research/sources/desk-mcp/desk-mcp.mjs';
import { createSolanaToken } from '../../research/sources/solana-token/solana-token.mjs';
import { createDexscreener } from '../../research/sources/dexscreener/dexscreener.mjs';
import { createDefillamaProtocols } from '../../research/sources/defillama-protocols/defillama-protocols.mjs';
import { createNasdaqCalendar } from '../../research/sources/nasdaq-calendar/nasdaq-calendar.mjs';
import { createThelma } from '../../research/sources/thelma/thelma.mjs';

const NOW = Date.UTC(2026, 10, 8, 12);
const ok = body => ({ ok: true, status: 200, json: async () => body });
const TOKEN = '0x' + 'ab'.repeat(20), A = '0x' + '11'.repeat(20), B = '0x' + '22'.repeat(20), ZERO = '0x' + '0'.repeat(40);
const topic = a => '0x' + a.slice(2).padStart(64, '0');
const amount = n => '0x' + (BigInt(n) * 10n ** 18n).toString(16);

function rpc({ tooMany = false } = {}) {
  const ranges = [];
  const fetchImpl = async (url, init) => {
    const { method, params, id } = JSON.parse(init.body), reply = result => ok({ jsonrpc: '2.0', id, result });
    if (method === 'eth_blockNumber') return reply('0x' + (1_000_000).toString(16));
    if (method === 'eth_call') {
      const data = params[0].data;
      if (data === '0x313ce567') return reply('0x' + '12'.padStart(64, '0'));
      if (data === '0x95d89b41') return reply('0x' + '20'.padStart(64, '0') + '4'.padStart(64, '0') + Buffer.from('NVDA').toString('hex').padEnd(64, '0'));
      if (data === '0x18160ddd') return reply(amount(1000));
      // The zero address holds burned tokens; it is not a holder.
      if (data.startsWith('0x70a08231')) return reply(data.endsWith(A.slice(2)) ? amount(300) : data.endsWith(B.slice(2)) ? amount(50) : data.endsWith(ZERO.slice(2)) ? amount(500) : '0x0');
    }
    if (method === 'eth_getLogs') {
      const from = parseInt(params[0].fromBlock, 16), to = parseInt(params[0].toBlock, 16);
      ranges.push([from, to]);
      if (tooMany && to - from > 20_000) return ok({ jsonrpc: '2.0', id, error: { code: -32005, message: 'query returned more than 10000 results' } });
      if (to < 999_000) return reply([]);
      return reply([
        { blockNumber: '0x' + (999_990).toString(16), transactionHash: '0x1', topics: [TOPIC, topic(ZERO), topic(A)], data: amount(100) },
        { blockNumber: '0x' + (999_995).toString(16), transactionHash: '0x2', topics: [TOPIC, topic(A), topic(B)], data: amount(40) },
        { blockNumber: '0x' + (999_999).toString(16), transactionHash: '0x3', topics: [TOPIC, topic(B), topic(ZERO)], data: amount(5) }]);
    }
    return ok({ jsonrpc: '2.0', id, error: { message: 'unknown' } });
  };
  return { chain: createRobinhoodChain({ fetchImpl, now: () => NOW, sleep: async () => {} }), ranges };
}
const TOPIC = '0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef';

test('Robinhood Chain transfers: window chunks under the 30,000-block cap, mints and burns from the zero address, newest first', async () => {
  const { chain, ranges } = rpc();
  const r = await chain.transfers({ token: TOKEN, hours: 1 });
  assert.ok(ranges.every(([a, b]) => b - a < 30_000), 'every query stays under the cap');
  assert.equal(ranges.length, 2, 'one hour is about 35,600 blocks: two queries');
  assert.equal(r.symbol, 'NVDA');
  assert.deepEqual(r.recent.map(x => x.tx), ['0x3', '0x2', '0x1']);
  assert.equal(r.minted, 100);
  assert.equal(r.burned, 5);
  assert.equal(decodeString('0x' + Buffer.from('USDG').toString('hex').padEnd(64, '0')), 'USDG', 'bytes32 symbols decode too');
});

test('a range with too many logs is split in two and retried', async () => {
  const { chain, ranges } = rpc({ tooMany: true });
  const r = await chain.transfers({ token: TOKEN, hours: 1 });
  assert.ok(ranges.some(([a, b]) => b - a + 1 === 25_000), 'the full chunk was tried first');
  assert.ok(ranges.some(([a, b]) => b - a + 1 <= 12_500), 'then split in two');
  assert.equal(r.count, 3, 'the split halves still return the logs');
});

test('window holders: balances of the addresses that received, the zero address left out, shares of supply', async () => {
  const { chain } = rpc();
  const r = await chain.holders({ token: TOKEN, hours: 1 });
  assert.deepEqual(r.holders.map(h => [h.address, h.balance, h.share]), [[A, 300, 0.3], [B, 50, 0.05]]);
  assert.equal(r.total_supply, 1000);
  assert.match(r.note, /Not a full holder list/);
});

test('the desk collector client reads structured results and says plainly when the collector is down', async () => {
  const desk = createDeskMcp({ url: 'http://127.0.0.1:9/mcp', fetchImpl: async () => ok({ jsonrpc: '2.0', id: 1, result: { content: [{ type: 'text', text: '{"rows":[1]}' }] } }) });
  assert.deepEqual(await desk.callTool('get_tape'), { rows: [1] });
  const down = createDeskMcp({ url: 'http://127.0.0.1:9/mcp', fetchImpl: async () => { throw Object.assign(new TypeError('fetch failed'), { cause: { code: 'ECONNREFUSED' } }); } });
  await assert.rejects(down.callTool('get_tape'), /desk collector at 127\.0\.0\.1:9 is not answering \(ECONNREFUSED\)/);
});

test('Solana token: authorities and supply from the mint; a rate-limited holder call leaves concentration unavailable, not zero', async () => {
  let largest = 0;
  const fetchImpl = async (url, init) => {
    const { method, id } = JSON.parse(init.body);
    if (method === 'getAccountInfo') return ok({ id, result: { value: { owner: 'TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA', data: { parsed: { type: 'mint', info: { decimals: 6, supply: '1000000000', mintAuthority: 'Auth1111111111111111111111111111111111111111', freezeAuthority: null } } } } } });
    largest += 1;
    return { ok: false, status: 429, json: async () => ({ error: { code: 429, message: 'Too many requests' } }) };
  };
  const r = await createSolanaToken({ fetchImpl, sleep: async () => {}, now: () => NOW }).token({ mint: 'JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN' });
  assert.equal(r.supply, 1000);
  assert.equal(r.mint_authority, 'Auth1111111111111111111111111111111111111111');
  assert.equal(r.largest_accounts, null);
  assert.equal(r.top10_share, null);
  assert.match(r.largest_error, /rate-limited getTokenLargestAccounts/);
  assert.equal(largest, 3, 'tried three times with backoff');
});

test('Dexscreener pairs sorted by liquidity; DefiLlama protocol found by name with chains and fees', async () => {
  const dex = createDexscreener({ fetchImpl: async () => ok({ pairs: [{ chainId: 'solana', dexId: 'a', liquidity: { usd: 10 }, volume: { h24: 5 }, baseToken: { address: 'X'.repeat(32) } }, { chainId: 'solana', dexId: 'b', liquidity: { usd: 99 }, volume: { h24: 1 }, baseToken: { address: 'X'.repeat(32) } }, { chainId: 'base', dexId: 'c', liquidity: { usd: 1e9 } }] }) });
  const p = await dex.pairs({ token: 'X'.repeat(32), chain: 'solana' });
  assert.deepEqual(p.pairs.map(x => x.dex), ['b', 'a']);
  assert.equal(p.liquidity_usd, 109);
  const seen = [];
  const llama = createDefillamaProtocols({ now: () => NOW, fetchImpl: async url => { seen.push(url); return url.includes('/protocols') ? ok([{ name: 'Aave V3', slug: 'aave-v3', parentProtocol: 'parent#aave', category: 'Lending', tvl: 2e10, change_1d: 1.5, chainTvls: { Ethereum: 1.5e10, Base: 2e9, 'Ethereum-borrowed': 9e9, borrowed: 9.5e9 } }, { name: 'Aave V2', slug: 'aave-v2', tvl: 1e8 }]) : ok({ total24h: 3e6, total7d: 2e7, total30d: 9e7 }); } });
  const a = await llama.protocol({ name: 'aave v3' });
  assert.deepEqual(a.chains.map(c => c.chain), ['Ethereum', 'Base'], 'borrowed and staking splits are not chains');
  assert.equal(a.borrowed, 9.5e9, 'outstanding borrowing is reported, so "how much is borrowed" has an answer (2026-11-10)');
  assert.equal((await llama.protocol({ name: 'aave-v2' })).borrowed, null, 'a protocol without the figure says null, never 0');
  assert.equal(a.fees.h24, 3e6);
  assert.equal(a.fees_scope, 'the aave family');
  assert.ok(seen.some(u => u.includes('/summary/fees/aave?')), 'fees read for the parent protocol');
  await llama.protocol({ name: 'aave-v2' });
  assert.equal(seen.filter(u => u.endsWith('/protocols')).length, 1, 'the protocols list is cached');
});

test('Nasdaq earnings skip weekends, parse money, filter symbols; THELMA states its age and refuses unknown symbols', async () => {
  const dates = [];
  const nasdaq = createNasdaqCalendar({ now: () => Date.UTC(2026, 10, 7), fetchImpl: async url => { const d = new URL(url).searchParams.get('date'); dates.push(d); return ok({ data: { rows: d === '2026-11-10' ? [{ symbol: 'TDG', name: 'Transdigm', time: 'time-pre-market', marketCap: '$70,000,000,000', epsForecast: '$9.90', lastYearEPS: '($0.50)', noOfEsts: '5' }, { symbol: 'PBR', marketCap: '$121,154,085,000', time: 'time-after-hours', epsForecast: '' }] : [] } }); } });
  const e = await nasdaq.earnings({ days: 4 });
  assert.deepEqual(dates, ['2026-11-09', '2026-11-10'], 'Saturday and Sunday are skipped');
  assert.deepEqual(e.reports.map(r => r.symbol), ['PBR', 'TDG'], 'largest first on a date');
  assert.equal(e.reports[1].last_year_eps, -0.5);
  assert.equal(e.reports[0].eps_forecast, null, 'a blank forecast is null, not zero');
  assert.deepEqual((await nasdaq.earnings({ days: 4, symbols: ['tdg'] })).reports.map(r => r.symbol), ['TDG']);
  const thelma = createThelma({ now: () => NOW, fetchImpl: async () => ok({ as_of: '2026-09-28', model_targets: { rows: [{ rank: 1, symbol: 'MSFT', expected_return_pct: 13.67, verdict: 'study' }, { rank: 2, symbol: 'NVDA', expected_return_pct: 20.1 }] } }) });
  const t = await thelma.panel({});
  assert.deepEqual(t.targets.map(x => x.symbol), ['NVDA', 'MSFT']);
  assert.equal(t.age_days, 41);
  assert.match(t.note, /41 days old/);
  const outside = await thelma.panel({ symbol: 'ZZZ' });
  assert.deepEqual([outside.covered, outside.universe, outside.targets.length], [false, 2, 0], 'a stock outside the universe is an answer with its size, not an error');
  assert.match(outside.note, /cover 2 names and do not include ZZZ/);
});

test('holder and transfer tools take a stock ticker and resolve it to the official token', async () => {
  const { researchTools } = await import('../research-mcp.mjs');
  const asked = [];
  const tools = researchTools({}, {}, {
    deskMcp: { callTool: async (name, args) => (asked.push([name, args]), { results: [{ symbol: 'NVDAX', token: '0x' + '99'.repeat(20) }, { symbol: 'NVDA', token: TOKEN }] }) },
    robinhoodChain: { holders: async a => ({ kind: 'token_holders', token: a.token }), transfers: async a => ({ kind: 'chain_transfers', token: a.token }) } });
  const call = (name, args) => tools.find(t => t.name === name).handler(args);
  assert.equal((await call('token_holders', { symbol: 'nvda' })).token, TOKEN, 'the exact ticker, not the first partial match');
  assert.equal((await call('chain_transfers', { token: A })).token, A, 'an address is used as given');
  assert.deepEqual(asked, [['search_stock_tokens', { query: 'nvda', limit: 5 }]]);
  await assert.rejects(call('token_holders', {}), /token \(0x address\) or symbol/);
});
