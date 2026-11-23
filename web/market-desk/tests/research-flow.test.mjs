import assert from 'node:assert/strict';
import { collectStockFlow } from '../harness-collect.mjs';
const now = 2000, token = '0x' + '1'.repeat(40);
const data = { schema: 'stock-flow/v1', chain_id: 4663, generated_at: now, window: { collecting_since: 1000 },
  stocks: [{ token, symbol: 'NVDA', live: { m15: { in_usd: 100, out_usd: 40, legs: 3, unpriced: 0 } } }] };
const collect = body => collectStockFlow({ fetchImpl: async () => ({ ok: true, text: async () => JSON.stringify(body) }), now: () => now,
  source: 'http://127.0.0.1', pools: [{ token, symbol: 'NVDA' }] });
assert.equal((await collect(data))[0].value.net_usd, 60);
assert.deepEqual(await collect({ ...data, window: { collecting_since: 1200 } }), [], 'the rolling window must be warmed up');
assert.deepEqual(await collect({ ...data, stocks: [{ ...data.stocks[0], live: { m15: { ...data.stocks[0].live.m15, unpriced: 1 } } }] }), [], 'unpriced flow must not become a numeric feature');
assert.deepEqual(await collect({ ...data, stocks: [{ ...data.stocks[0], token: '0x' + '2'.repeat(40) }] }), [], 'a same-symbol impostor must not join');
console.log('research flow: warmup, priced legs and exact token identity passed');
