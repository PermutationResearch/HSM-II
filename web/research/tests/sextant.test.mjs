// Sextant swap quotes (2026-11-09). The reader parses the solver's real QuoteResponse (src/quotes/wire.rs: amountOutNet,
// route[].shareBps, certificate.gapBps), converts whole-token amounts to exact integers, stays quote-only, and says how
// to start the solver when none answers. The agent permits and labels the tools from the source manifest alone.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createSextant, sextantTools, toUnits, fromUnits } from '../sources/sextant/sextant.mjs';
import { runAgentTurn } from '../core/local-research-agent.mjs';
import { SOURCE_MANIFESTS } from '../sources/index.mjs';

const NVDA = '0x' + 'a'.repeat(40), NATIVE = '0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee';
const SOLVER = { chain: 'robinhood', chainId: 4663, liquiditySource: 'amm', slippageBps: 50, block: 102900000, blockTimestamp: 1794200000,
  amountIn: '250000000000000000000', amountOutGross: '12400000000000000000', amountOutNet: '12345678900000000000', minAmountOutNet: '12283950000000000000',
  feeBps: 0, priceImpactBps: 41, midAmountOut: '12396000000000000000',
  route: [{ shareBps: 7000, amountIn: '175000000000000000000', amountOut: '8640000000000000000', hops: [{ protocol: 'uniswap_v3', venue: 'uniswap', pool: '0x' + '1'.repeat(40), feePpm: 3000 }] },
    { shareBps: 3000, amountIn: '75000000000000000000', amountOut: '3705678900000000000', hops: [{ protocol: 'uniswap_v2', venue: 'sushiswap', pool: '0x' + '2'.repeat(40), feeBps: 30 }] }],
  certificate: { mode: 'dual', scope: 'graph', status: 'certified', gapWei: '1200000000000000', boundWei: '12347000000000000000', gapBps: '0.9720' } };

function solver(response = SOLVER, status = 200) {
  const sent = [];
  const fetchImpl = async (url, init) => { sent.push({ url, body: init.body ? JSON.parse(init.body) : null }); return new Response(JSON.stringify(response), { status }); };
  return { sent, sextant: createSextant({ fetchImpl, now: () => 1794200100000 }) };
}
const quoteTool = (sextant, opts) => sextantTools(sextant, { resolve: async ({ symbol }) => { assert.equal(symbol, 'NVDA'); return NVDA; }, meta: async () => ({ decimals: 18, symbol: 'NVDA' }), ...opts })[0];

test('a quote reads the solver\'s own field names: net output, route split and certificate', async () => {
  const { sextant } = solver();
  const q = await quoteTool(sextant).handler({ token_in: 'NVDA', token_out: 'ETH', amount: '250' });
  assert.equal(q.amount_out, '12345678900000000000', 'output is amountOutNet, exact');
  assert.equal(q.amount_out_units, '12.3456789', 'and in whole tokens');
  assert.equal(q.min_amount_out_units, '12.28395');
  assert.equal(q.effective_price, '0.049382', 'price is computed in integers');
  assert.deepEqual(q.legs.map(l => [l.share_bps, l.hops[0].venue, l.hops[0].fee_bps]), [[7000, 'uniswap', 30], [3000, 'sushiswap', 30]], 'legs carry share, venue and fee');
  assert.deepEqual([q.certificate.status, q.certificate.gap_bps, q.certificate.gap_units], ['certified', 0.972, '0.0012'], 'the certificate keeps status, gap in bp and in tokens');
  assert.equal(q.price_impact_bps, 41);
  assert.equal(q.chain, 'Robinhood Chain');
});

test('tickers and whole-token sizes become exact integers; ETH is the native coin', async () => {
  const { sextant, sent } = solver();
  await quoteTool(sextant).handler({ token_in: 'NVDA', token_out: 'ETH', amount: '250.5' });
  assert.deepEqual(sent[0].body, { chainId: 4663, tokenIn: NVDA, tokenOut: NATIVE, amountIn: '250500000000000000000', slippageBps: 50 }, 'the request is exact and names no recipient');
  assert.equal(toUnits('0.000001', 6), '1');
  assert.throws(() => toUnits('1.1234567', 6), /more than 6 decimal places/);
  assert.equal(fromUnits('1000000000000000001', 18), '1.000000000000000001');
});

test('the tools stay quote-only: wallet-shaped arguments are refused before anything is sent', async () => {
  const { sextant, sent } = solver();
  for (const key of ['recipient', 'sender', 'wallet', 'txOrigin']) await assert.rejects(sextant.quote({ token_in: NVDA, token_out: NATIVE, amount_in: '1', [key]: NVDA }), /quote-only/, key);
  assert.equal(sent.length, 0);
});

// 2026-11-11: a Claude chat asked for 50k USDC → ETH on Ethereum, passed the USDC address without decimals and failed.
test('well-known tokens on Ethereum and BNB Chain bring their own decimals, by ticker or by address', async () => {
  const USDC = '0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48';
  for (const token_in of ['USDC', 'usdc', USDC.toUpperCase().replace('0X', '0x')]) {
    const { sextant, sent } = solver();
    const q = await quoteTool(sextant).handler({ chain: 'ethereum', token_in, token_out: 'ETH', amount: '50000' });
    assert.deepEqual([sent[0].body.tokenIn, sent[0].body.amountIn, q.symbol_in, q.decimals_in], [USDC, '50000000000', 'USDC', 6], token_in);
  }
  const { sextant, sent } = solver();
  await quoteTool(sextant).handler({ chain: 'bsc', token_in: 'BNB', token_out: 'USDT', amount: '2' });
  assert.deepEqual([sent[0].body.tokenOut, sent[0].body.amountIn], ['0x55d398326f99059ff775485246999027b3197955', '2000000000000000000'], 'BNB Chain USDT by ticker');
});

test('a ticker off Robinhood Chain asks for an address, and a size needs decimals', async () => {
  const { sextant } = solver();
  await assert.rejects(quoteTool(sextant).handler({ chain: 'ethereum', token_in: 'NVDA', token_out: 'ETH', amount: '1' }), /pass the 0x token address/);
  await assert.rejects(quoteTool(sextant).handler({ chain: 'ethereum', token_in: '0x' + 'b'.repeat(40), token_out: 'ETH', amount: '1' }), /decimals/);
});

test('no solver running: the quote says how to start one and health reports it plainly', async () => {
  const down = createSextant({ fetchImpl: async () => { throw new TypeError('fetch failed'); } });
  await assert.rejects(down.quote({ token_in: NVDA, token_out: NATIVE, amount_in: '1' }), /not reachable at http:\/\/127\.0\.0\.1:8899: start the local solver/);
  const h = await down.health();
  assert.deepEqual([h.reachable, h.ready], [false, false]);
  const { sextant } = solver({ error: 'chain mismatch', chain: 'bsc' }, 409);
  await assert.rejects(sextant.quote({ token_in: NVDA, token_out: NATIVE, amount_in: '1' }), /serves another chain \(bsc\)/);
});

test('a labelled source tool is permitted and labelled from its manifest alone', async () => {
  const label = SOURCE_MANIFESTS.find(m => m.id === 'sextant').tools.find(t => t.name === 'get_swap_quote').label;
  assert.ok(label, 'the manifest carries the label');
  let ran = 0;
  const tool = { name: 'get_swap_quote', description: 'quote', inputSchema: { type: 'object', properties: {}, additionalProperties: true }, handler: async () => { ran++; return { kind: 'swap_quote', amount_out_units: '1' }; } };
  const events = [];
  await runAgentTurn({ question: 'What does 250 NVDA get in ETH?', tools: [tool], emit: e => events.push(e),
    modelCall: async (input) => input.messages.some(m => m.role === 'tool') ? { content: 'Quoted.', tool_calls: [] } : { tool_calls: [{ id: 'q', function: { name: 'get_swap_quote', arguments: { token_in: 'NVDA', token_out: 'ETH', amount: '250' } } }] } });
  assert.equal(ran, 1, 'the agent ran the tool');
  assert.ok(events.some(e => e.type === 'step' && e.text === label), 'the work log shows the manifest label');
});

// Live Claude chat, 2026-11-11: the answer said "you receive the quoted ETH output amount (amount_out_units)" with no
// number. Whole-token amounts were decimal strings, which get no reference token, and the model may not type digits.
// Number twins sit beside the exact strings the card reads.
test('whole-token amounts and the price also come as numbers, so the answer can cite them', async () => {
  const { createNumericReferences } = await import('../core/grounded-numbers.mjs');
  const { sextant } = solver();
  const q = await quoteTool(sextant).handler({ token_in: 'NVDA', token_out: 'ETH', amount: '250' });
  assert.deepEqual([q.amount_in_tokens, q.amount_out_tokens, q.min_amount_out_tokens, q.mid_amount_out_tokens, q.effective_price_value], [250, 12.3456789, 12.28395, 12.396, 0.049382]);
  assert.equal(q.amount_out_units, '12.3456789', 'the exact string stays for the card');
  const shown = createNumericReferences().add('get_swap_quote', q);
  assert.ok(shown.some(r => r.path === 'amount_out_tokens' && r.value === 12.3456789), 'the output amount gets a token the model is shown');
});
