import { writeOfficialFixture } from './official-fixture.mjs';
import assert from 'node:assert/strict';
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
const dir = mkdtempSync(join(tmpdir(), 'stock-oracle-'));
const token = '0x' + '1'.repeat(40), second = '0x' + '2'.repeat(40);
writeFileSync(join(dir, 'issuers.json'), JSON.stringify({ schema: 'issuers/v1', issuers: [
  { address: token, symbol: 'NVDA', decimals: 18 }, { address: second, symbol: 'AAPL', decimals: 18 },
] }));
writeOfficialFixture(join(dir, 'official.json'), [{address:token,symbol:'NVDA'}, {address:second,symbol:'AAPL'}]);
process.env.OFFICIAL_STOCK_SEED_PATH = join(dir, 'official.json');
process.env.OFFICIAL_STOCK_CACHE_PATH = '';
Object.assign(process.env, { RPC_DISABLED: '1', CAPTURE_DB_PATH: '', ISSUER_REGISTRY_PATH: join(dir, 'issuers.json'), RPC_HTTP_URL: 'https://oracle-rpc.test', MIN_RPC_INTERVAL_MS: '1' });
const word = n => BigInt(n).toString(16).padStart(64, '0');
const now = Math.floor(Date.now() / 1000);
let paused = 0, fail = false, fork = false, headerReads = 0;
const hash = '0x' + 'a'.repeat(64);
const fetchBefore = globalThis.fetch;
globalThis.fetch = async (_url, options) => {
  const answer = r => {
    if (r.method === 'eth_chainId') return '0x1237';
    if (r.method === 'eth_getBlockByNumber') return { number: '0x64', timestamp: '0x' + now.toString(16), hash: fork && ++headerReads > 2 ? '0x' + 'b'.repeat(64) : hash };
    assert.equal(r.params[1], '0x64', 'reference and pause reads must share the selected block');
    const {to, data} = r.params[0];
    if (data === '0xfeaf968c') return '0x' + [1, 23100000000, now, now, 1].map(word).join('');
    if (to === token && fail) return null;
    if (data === '0xa60bf13d') return '0x' + word(10n ** 18n);
    if (data === '0x7706ba52') return '0x' + word(to === token ? paused : 0);
    return '0x';
  };
  const body = JSON.parse(options.body), one = r => ({ id: r.id, result: answer(r) });
  return new Response(JSON.stringify(Array.isArray(body) ? body.map(one) : one(body)), { status: 200 });
};
try {
  // Read-only offline import loads the persisted issuer registry; explicit
  // refresh is exercised through the same function the live timer invokes.
  process.env.RPC_DISABLED = '0';
  const { refreshLatestRounds, stocksPayload } = await import('../server.mjs');
  const row = () => stocksPayload({ discover: false }).rows.find(r => r.token === token);
  await refreshLatestRounds();
  assert.equal(row().oracle_usd, 231, 'a restored stock must get its oracle without waiting for another stock trade');
  assert.equal(row().trade_price_usd, null, 'a reference never fabricates an observed execution price');
  paused = 1;
  await refreshLatestRounds();
  assert.equal(row().oracle_usd, null);
  assert.equal(row().oracle_status, 'paused');
  fail = true;
  await refreshLatestRounds();
  assert.equal(row().oracle_status, 'contract_state_unavailable');
  assert.equal(stocksPayload({ discover: false }).rows.find(r => r.token === second).oracle_usd, 231, 'one failed contract must not hide another stock reference');
  fail = false; paused = 0; fork = true;
  await refreshLatestRounds();
  assert.equal(row().oracle_usd, null, 'a torn snapshot must not publish newly recovered contract state');
  console.log('stock oracle: restart recovery, same-block state, pause/failure isolation, unknown execution and reorg rejection passed');
} finally { globalThis.fetch = fetchBefore; rmSync(dir, { recursive: true, force: true }); }
