import assert from 'node:assert/strict';
process.env.RPC_DISABLED = '0';
process.env.CAPTURE_DB_PATH = '';
process.env.ISSUER_REGISTRY_PATH = '';
process.env.OFFICIAL_STOCK_SEED_PATH = '';
process.env.OFFICIAL_STOCK_CACHE_PATH = '';
process.env.RPC_HTTP_URL = 'https://catalog-rpc.test';
process.env.MIN_RPC_INTERVAL_MS = '1';
process.env.STOCK_CATALOG_PROBES_PER_RUN = '8';
const word = n => '0x' + BigInt(n).toString(16).padStart(64, '0');
const symbol = '0x' + Buffer.from('TEST').toString('hex').padEnd(64, '0');
const header = { number: '0x64', hash: '0x' + 'a'.repeat(64), timestamp: '0x64' };
let failProbe = true;
const originalFetch = globalThis.fetch;
globalThis.fetch = async (url, options) => {
  if (new URL(url).hostname !== 'catalog-rpc.test') throw new Error('Public tape unavailable');
  const answer = r => {
    if (r.method === 'eth_chainId') return '0x1237';
    if (r.method === 'eth_getBlockByNumber') return header;
    assert.equal(r.params[1], '0x64', 'all discovery contract reads use the selected block');
    const selector = r.params[0].data;
    if (selector === '0xa60bf13d') return failProbe ? null : word(10n ** 18n);
    if (selector === '0x7706ba52') return word(0);
    if (selector === '0x313ce567') return word(18);
    return symbol;
  };
  const body = JSON.parse(options.body);
  const one = r => ({ id: r.id, result: answer(r) });
  return new Response(JSON.stringify(Array.isArray(body) ? body.map(one) : one(body)), { status: 200 });
};
try {
  const { refreshStockCatalog, stocksPayload } = await import('../server.mjs');
  await refreshStockCatalog();
  let report = stocksPayload();
  assert.ok(report.coverage.catalog.pending_candidates > 0, 'known candidate addresses must be queued even when public tape is unavailable');
  assert.equal(report.rows.length, 0, 'candidate symbols cannot admit equities without passing contract probes');
  failProbe = false;
  // Advance the retry cooldown without sleeping.
  const originalNow = Date.now;
  Date.now = () => originalNow() + 301_000;
  try { await refreshStockCatalog(); } finally { Date.now = originalNow; }
  report = stocksPayload();
  assert.equal(report.rows.length, 0, 'a passing interface probe never authenticates issuer identity');
  assert.equal(report.candidates.length, 8, 'successful retries preserve candidates for inspection');
  assert.equal(report.coverage.catalog.state, 'discovering');
  assert.equal(report.coverage.catalog.snapshot.block_number, 100);
  console.log('stock discovery: public-feed outage, candidate-only seeds, pinned probes, retries and progress passed');
} finally { globalThis.fetch = originalFetch; }
