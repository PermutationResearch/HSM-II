import assert from 'node:assert/strict';
import { createOfficialStockRegistry, parseOfficialAssetsDetailed, OFFICIAL_STOCK_SOURCE, REFRESH_BACKOFF_BASE, REFRESH_BACKOFF_MAX } from '../official-stocks.mjs';
const addr = n => '0x' + n.toString(16).padStart(40, '0');
const asset = (n, over = {}) => ({ tokenSymbol: 'S' + n, tokenName: 'Stock ' + n, tokenDecimals: 18, status: 'ASSET_STATUS_ACTIVE', deployments: [{ chainId: 4663, contractAddress: addr(n) }], ...over });

// a bad row costs that row, not the catalog
{
  const parsed = parseOfficialAssetsDetailed({ assets: [asset(1), asset(2, { tokenDecimals: 'x' }), { tokenSymbol: 'X' }, asset(3), asset(4), asset(4, { tokenSymbol: 'DUP' }), asset(5, { tokenSymbol: '  ' })] });
  assert.deepEqual([...parsed.entries.keys()], [addr(1), addr(3)], 'valid rows survive; malformed rows and both listings of a duplicated address are dropped');
  assert.equal(parsed.rejected_rows, 5);
  assert.throws(() => parseOfficialAssetsDetailed({ assets: [asset(1, { tokenDecimals: -1 }), asset(2, { deployments: [] })] }), /No valid official deployments/, 'zero valid rows still fails closed');
  assert.throws(() => parseOfficialAssetsDetailed({ assets: [asset(1, { deployments: [{ chainId: 1, contractAddress: addr(1) }] })] }), /No official deployments/);
  assert.throws(() => parseOfficialAssetsDetailed({ assets: [] }), /empty/);
}

let now = 1_000_000, reads = 0, mode = 'ok', body = { assets: [asset(1), asset(2), asset(2, { tokenSymbol: 'DUP' })] }, retryAfter = null;
const fetchImpl = async () => {
  reads++;
  if (mode === 'throw') throw new Error('outage');
  if (mode === '429') return { ok: false, status: 429, headers: { get: name => name === 'retry-after' ? retryAfter : null } };
  return new Response(JSON.stringify(body));
};
const registry = createOfficialStockRegistry({ now: () => now, fetchImpl });
let result = await registry.refresh();
assert.deepEqual(result, { updated: true, changed: true, rejected_rows: 2 }, 'first load is a change and reports rejected rows');
assert.equal(registry.status().rejected_rows, 2); assert.equal(registry.status().listed_contracts, 1);
assert.equal(registry.get(addr(2)), null, 'a duplicated address is not authenticated');

// same content, newer fetch: fresh but unchanged, so the caller can skip its rebuild
now += 240;
result = await registry.refresh();
assert.deepEqual(result, { updated: true, changed: false, rejected_rows: 2 });
assert.equal(registry.status().age_seconds, 0, 'an unchanged catalog still renews its freshness');
body = { assets: [asset(1), asset(3)] };
now += 240; result = await registry.refresh();
assert.deepEqual(result, { updated: true, changed: true, rejected_rows: 0 }, 'new content is a change');
now += 240; body = { assets: [asset(1, { currentMultiplier: '4' }), asset(3)] };
assert.equal((await registry.refresh()).changed, true, 'a multiplier change is a content change');

// failures back off exponentially without fetching, capped at 30 minutes
mode = 'throw'; reads = 0;
const waits = [];
for (let i = 0; i < 8; i++) {
  now += REFRESH_BACKOFF_MAX + 1; // always past the previous backoff
  const before = now;
  result = await registry.refresh();
  assert.equal(result.updated, false); assert.equal(result.changed, false);
  waits.push(registry.status().retry_at - before);
}
assert.deepEqual(waits, [60, 120, 240, 480, 960, 1800, 1800, 1800], 'delay doubles from 60 s to a 30 minute ceiling');
assert.equal(reads, 8);
reads = 0; now += 10;
result = await registry.refresh();
assert.equal(reads, 0, 'no request while backing off'); assert.equal(result.skipped, 'backoff'); assert.equal(result.updated, false);
assert.equal(registry.status().consecutive_failures, 8);
assert.equal(registry.get(addr(1)).symbol, 'S1', 'the last good snapshot keeps serving through the outage');
now += REFRESH_BACKOFF_MAX; mode = 'ok';
assert.equal((await registry.refresh()).updated, true, 'recovery after backoff'); assert.equal(registry.status().consecutive_failures, 0); assert.equal(registry.status().retry_at, null);

// 429 honours Retry-After (seconds and HTTP date) but never returns sooner than the backoff
mode = '429'; retryAfter = '900';
now += 1000; await registry.refresh();
assert.equal(registry.status().retry_at - now, 900, 'Retry-After seconds');
now += 901; retryAfter = new Date((now + 700) * 1000).toUTCString();
await registry.refresh(); assert.equal(registry.status().retry_at - now, 700, 'Retry-After date');
now += 701; retryAfter = '5';
await registry.refresh(); assert.ok(registry.status().retry_at - now >= REFRESH_BACKOFF_BASE, 'a short Retry-After cannot undercut the backoff');
now += 100000; retryAfter = '999999';
await registry.refresh(); assert.equal(registry.status().retry_at - now, 3600, 'a huge Retry-After is capped at an hour');
assert.equal(OFFICIAL_STOCK_SOURCE, 'https://api.robinhood.com/rhj/assets');
console.log('official stocks refresh: per-row rejection, changed flag, exponential backoff and Retry-After passed');
