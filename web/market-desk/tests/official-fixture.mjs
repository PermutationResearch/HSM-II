import { writeFileSync } from 'node:fs';
import { OFFICIAL_STOCK_SOURCE, OFFICIAL_STOCK_SCHEMA, parseOfficialAssets } from '../official-stocks.mjs';
// Explicit synthetic issuer testimony for tests. Never loaded by production defaults.
export function officialSnapshot(entries, fetched_at = Math.floor(Date.now() / 1000)) {
  return { schema: OFFICIAL_STOCK_SCHEMA, source: OFFICIAL_STOCK_SOURCE, fetched_at, data: { assets: entries.map(entry => ({
    tokenSymbol: entry.symbol, tokenName: entry.name || entry.symbol, tokenDecimals: entry.decimals ?? 18,
    status: 'ASSET_STATUS_ACTIVE', deployments: [{ chainId: 4663, contractAddress: entry.address }],
  })) } };
}
export function officialEntries(entries, now) {
  const snapshot = officialSnapshot(entries, now);
  return [...parseOfficialAssets(snapshot.data, { fetchedAt: snapshot.fetched_at }).values()];
}
export function writeOfficialFixture(path, entries) { writeFileSync(path, JSON.stringify(officialSnapshot(entries))); }
