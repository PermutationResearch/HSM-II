import assert from 'node:assert/strict';
import { createStockQuoteClient } from '../stock-quotes.mjs';
import { OFFICIAL_STOCK_SOURCE } from '../official-stocks.mjs';
const address = `0x${'a'.repeat(40)}`, other = `0x${'b'.repeat(40)}`;
let time = 1788852000;
const issuer = { address, chain_id: 4663, symbol: 'AAPL', source: OFFICIAL_STOCK_SOURCE, fetched_at: time, current_multiplier: '2.000000000000000000' };
const quote = (changes = {}) => ({ tokenSymbol: 'AAPL', deployments: [{ contractAddress: address, chainId: 4663 }], currency: 'USD', bid: '100', ask: '102', generatedAt: new Date(time * 1000).toISOString(), isTradingHalt: false, ...changes });
const response = body => ({ ok: true, text: async () => JSON.stringify(body) });
let body = { quotes: [quote()] }, fail = false, requests = 0;
const client = createStockQuoteClient({ issuers: () => [issuer], now: () => time, minRequestIntervalMs: 0,
  fetchImpl: async () => { requests++; if (fail) throw new Error('offline'); return response(body); } });
assert.equal(client.get(address).status, 'pending');
await client.refresh();
assert.equal(client.get(address).underlying_mid_usd, 101, 'quote exists without a single observed trade');
assert.equal(client.get(address).token_mid_usd, 202, 'shares-per-token applied exactly once');
assert.equal(client.get(other).status, 'unverified');
await client.refresh();
assert.equal(requests, 1, 'respect the provider cache window');
time += 31; fail = true; await client.refresh();
assert.equal(client.get(address).status, 'available', 'short outage keeps explicitly timestamped current quote');
assert.equal(client.status().error, 'offline');
time += 121;
assert.equal(client.get(address).status, 'stale');
assert.equal(client.get(address).underlying_mid_usd, null, 'stale quote never returned as current');
assert.equal(client.get(address).last_underlying_mid_usd, 101);
fail = false;
for (const changes of [
  { deployments: [{ contractAddress: other, chainId: 4663 }] },
  { deployments: [{ contractAddress: address, chainId: 1 }] },
  { tokenSymbol: 'IMPOSTOR' }, { currency: 'EUR' }, { bid: '105', ask: '102' },
  { bid: '' }, { generatedAt: new Date((time + 3600) * 1000).toISOString() },
]) {
  const bad = createStockQuoteClient({ issuers: () => [issuer], now: () => time, minRequestIntervalMs: 0, fetchImpl: async () => response({ quotes: [quote(changes)] }) });
  await bad.refresh();
  assert.equal(bad.get(address).underlying_mid_usd, null, `reject unsupported quote: ${JSON.stringify(changes)}`);
}
const halted = createStockQuoteClient({ issuers: () => [issuer], now: () => time, minRequestIntervalMs: 0, fetchImpl: async () => response({ quotes: [quote({ isTradingHalt: true })] }) });
await halted.refresh();
assert.equal(halted.get(address).status, 'halted');
assert.equal(halted.get(address).underlying_mid_usd, null);
issuer.fetched_at = time - 601;
body = { quotes: [quote()] }; await client.refresh();
assert.equal(client.get(address).token_mid_usd, 202, 'one missed 240 s catalog poll (metadata 10 minutes old) keeps token conversion');
issuer.fetched_at = time - 901;
assert.equal(client.get(address).underlying_mid_usd, 101);
assert.equal(client.get(address).token_mid_usd, null, 'aged corporate-action metadata cannot convert token value');
assert.equal(client.get(address).token_conversion_status, 'catalog_stale', 'the row says why it has no token price');
issuer.fetched_at = time;
issuer.pending_multiplier = '4'; issuer.pending_multiplier_effective_time = new Date(time * 1000).toISOString();
assert.equal(client.get(address).token_mid_usd, null, 'effective pending corporate action blocks old multiplier');
issuer.fetched_at = time - 86401;
assert.equal(client.get(address).status, 'unverified', 'expired issuer cannot retain an authenticated quote');
const abort = new AbortController(); abort.abort();
let called = false;
const cancelled = createStockQuoteClient({ issuers: () => [{ ...issuer, fetched_at: time }], now: () => time, signal: abort.signal, minRequestIntervalMs: 0, fetchImpl: async () => { called = true; return response(body); } });
await cancelled.refresh(); assert.equal(called, false);
const bulkIssuers = Array.from({ length: 194 }, (_, i) => ({ ...issuer, fetched_at: time, symbol: `STOCK${i}`, address: `0x${(i + 1).toString(16).padStart(40, '0')}`, pending_multiplier: '' }));
let bulkCalls = 0, missingFirst = false;
const bulk = createStockQuoteClient({ issuers: () => bulkIssuers, now: () => time, minRequestIntervalMs: 0,
  fetchImpl: async url => {
    bulkCalls++;
    assert.equal(url, 'https://api.robinhood.com/rhj/prices', 'one documented all-stock endpoint');
    return response({ quotes: bulkIssuers.filter((entry, i) => !missingFirst || i !== 0).map((entry, i) => quote({ tokenSymbol: entry.symbol, deployments: [{ contractAddress: entry.address, chainId: 4663 }], isTradingHalt: i === 193 })) });
  } });
await bulk.refresh();
assert.equal(bulkCalls, 1, 'one request covers the entire 194-contract catalog');
assert.equal(bulk.status().available, 193);
assert.equal(bulk.status().halted, 1);
assert.equal(bulk.status().completed, 194);
const firstQuoteTimestamp = bulk.get(bulkIssuers[0].address).generated_at;
missingFirst = true; time += 31; await bulk.refresh();
assert.equal(bulk.get(bulkIssuers[0].address).status, 'unavailable', 'missing deployment does not reuse the current quote');
assert.equal(bulk.get(bulkIssuers[0].address).underlying_mid_usd, null);
assert.equal(bulk.get(bulkIssuers[0].address).generated_at, firstQuoteTimestamp, 'missing quote never renews timestamp');
assert.equal(bulk.get(bulkIssuers[1].address).status, 'available', 'missing row does not discard valid independent rows');
let limitedCalls = 0;
const limited = createStockQuoteClient({ issuers: () => [{ ...issuer, fetched_at: time }], now: () => time, minRequestIntervalMs: 0,
  fetchImpl: async () => { limitedCalls++; return { ok: false, status: 429, headers: { get: () => '60' } }; } });
await limited.refresh();
assert.equal(limited.status().retry_at, time + 60);
time += 31; await limited.refresh();
assert.equal(limitedCalls, 1, 'rate limit cooldown overrides the normal refresh interval');
console.log('stock quotes: PASS');
