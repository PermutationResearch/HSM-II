// Issuer identity comes only from Robinhood's documented asset directory.
// runtime/issuers.json and contract interfaces are discovery hints, never trust roots.
import { readFileSync, mkdirSync, writeFileSync, renameSync } from 'node:fs';
import { dirname } from 'node:path';
export const OFFICIAL_STOCK_SOURCE = 'https://api.robinhood.com/rhj/assets';
export const OFFICIAL_STOCK_SCHEMA = 'official-stocks/v1';
export const CATALOG_MAX_AGE = 24 * 60 * 60;
const addressPattern = /^0x[0-9a-f]{40}$/;

/**
 * Parses the directory, skipping rows that cannot be trusted instead of rejecting every deployment for one bad row.
 * A malformed row is dropped; an address listed more than once is ambiguous, so every listing of it is dropped.
 * Fails closed (throws) when the body is not a directory or when no valid deployment for the chain remains.
 */
export function parseOfficialAssetsDetailed(body, { chainId = 4663, fetchedAt } = {}) {
  if (!Array.isArray(body?.assets) || !body.assets.length || body.assets.length > 10000) throw new Error('Invalid or empty official asset directory');
  const entries = new Map(), duplicated = new Set();
  let rejected = 0, sawChain = false;
  for (const asset of body.assets) {
    if (!Array.isArray(asset?.deployments)) { rejected++; continue; }
    for (const deployment of asset.deployments) {
      if (deployment?.chainId !== chainId) continue;
      sawChain = true;
      const address = String(deployment.contractAddress || '').toLowerCase();
      if (!addressPattern.test(address) || typeof asset.tokenSymbol !== 'string' || !asset.tokenSymbol.trim()
        || typeof asset.tokenName !== 'string' || !Number.isInteger(asset.tokenDecimals) || asset.tokenDecimals < 0 || asset.tokenDecimals > 255
        || typeof asset.status !== 'string') { rejected++; continue; }
      if (entries.has(address) || duplicated.has(address)) { rejected += entries.delete(address) ? 2 : 1; duplicated.add(address); continue; }
      entries.set(address, { address, chain_id: chainId, symbol: asset.tokenSymbol, name: asset.tokenName,
        asset_id: typeof asset.id === "string" ? asset.id : null,
        current_multiplier: typeof asset.currentMultiplier === "string" ? asset.currentMultiplier : null,
        pending_multiplier: typeof asset.pendingMultiplier === "string" ? asset.pendingMultiplier : null,
        pending_multiplier_effective_time: asset.pendingMultiplierEffectiveTime ?? null,
        decimals: asset.tokenDecimals, asset_status: asset.status, isin: asset.isin || null,
        source: OFFICIAL_STOCK_SOURCE, fetched_at: fetchedAt });
    }
  }
  if (!entries.size) throw new Error(sawChain ? `No valid official deployments for chain ${chainId} (${rejected} rejected: malformed or duplicate)` : `No official deployments for chain ${chainId}`);
  return { entries, rejected_rows: rejected };
}

export function parseOfficialAssets(body, options) { return parseOfficialAssetsDetailed(body, options).entries; }

export function authenticatedIssuer(token, issuer, now = Math.floor(Date.now() / 1000)) {
  return issuer?.source === OFFICIAL_STOCK_SOURCE && issuer.chain_id === 4663
    && issuer.address === String(token).toLowerCase() && addressPattern.test(issuer.address)
    && Number.isSafeInteger(issuer.fetched_at) && issuer.fetched_at <= now + 60
    && now - issuer.fetched_at <= CATALOG_MAX_AGE ? issuer : null;
}

export const REFRESH_BACKOFF_BASE = 60, REFRESH_BACKOFF_MAX = 30 * 60, RETRY_AFTER_MAX = 60 * 60;
// Directory content, ignoring the fetch time: a refresh that changes only fetched_at renews freshness but is not a change.
const contentKey = entries => JSON.stringify([...entries.values()].map(({ fetched_at, ...rest }) => rest).sort((a, b) => a.address < b.address ? -1 : 1));
const retryAfterSeconds = (header, time) => {
  if (typeof header !== 'string' || !header.trim()) return null;
  const seconds = /^\d+$/.test(header.trim()) ? Number(header) : Date.parse(header) / 1000 - time;
  return Number.isFinite(seconds) && seconds > 0 ? seconds : null;
};

/**
 * refresh() resolves { updated, changed, rejected_rows }: `updated` means a new snapshot replaced the old one (its
 * age restarts), `changed` means the parsed catalog content differs, so callers can skip rebuilding derived state
 * when it does not. Failures back off exponentially (60 s doubling to 30 min; a 429 Retry-After is honoured up to
 * an hour) and resolve { updated: false, changed: false } without fetching while waiting. The 24 h fail-closed
 * staleness and exact chain/address identity rules are unchanged.
 */
export function createOfficialStockRegistry({ path = null, seedPath = null, chainId = 4663,
  now = () => Math.floor(Date.now() / 1000), fetchImpl = (...args) => fetch(...args), signal } = {}) {
  let snapshot = null, entries = new Map(), pending = null, error = null, persistenceError = null;
  let rejectedRows = 0, failures = 0, retryAt = 0, key = null;
  function validate(value) {
    if (value?.schema !== OFFICIAL_STOCK_SCHEMA || value.source !== OFFICIAL_STOCK_SOURCE
      || !Number.isSafeInteger(value.fetched_at) || value.fetched_at > now() + 60) throw new Error('Invalid official catalog snapshot');
    return parseOfficialAssetsDetailed(value.data, { chainId, fetchedAt: value.fetched_at });
  }
  // A bad cache cannot turn legacy interface evidence into authentication.
  for (const file of [seedPath, path].filter(Boolean)) {
    try {
      const value = JSON.parse(readFileSync(file, 'utf8'));
      const parsed = validate(value);
      if (!snapshot || value.fetched_at > snapshot.fetched_at) { snapshot = value; entries = parsed.entries; rejectedRows = parsed.rejected_rows; key = contentKey(entries); }
    } catch (failure) { if (failure.code !== 'ENOENT') error = failure.message; }
  }
  const failed = (message, retryHeader = null) => {
    error = message;
    if (signal?.aborted) return { updated: false, changed: false, rejected_rows: rejectedRows, error };
    failures++;
    const delay = Math.min(REFRESH_BACKOFF_MAX, REFRESH_BACKOFF_BASE * 2 ** Math.min(failures - 1, 20));
    const advised = retryAfterSeconds(retryHeader, now());
    retryAt = now() + (advised === null ? delay : Math.min(RETRY_AFTER_MAX, Math.max(delay, advised)));
    return { updated: false, changed: false, rejected_rows: rejectedRows, error };
  };
  return {
    values() { return [...entries.values()]; },
    get(token) { const entry = entries.get(String(token).toLowerCase()); return chainId === 4663 ? authenticatedIssuer(token, entry, now()) : null; },
    status() { return { source: OFFICIAL_STOCK_SOURCE, fetched_at: snapshot?.fetched_at ?? null,
      age_seconds: snapshot ? Math.max(0, now() - snapshot.fetched_at) : null,
      state: !snapshot ? 'unavailable' : now() - snapshot.fetched_at > CATALOG_MAX_AGE ? 'stale' : 'current',
      listed_contracts: entries.size, rejected_rows: rejectedRows, refreshing: Boolean(pending), error, persistence_error: persistenceError,
      consecutive_failures: failures, retry_at: retryAt > now() ? retryAt : null }; },
    refresh() {
      if (pending) return pending;
      if (now() < retryAt) return Promise.resolve({ updated: false, changed: false, rejected_rows: rejectedRows, skipped: 'backoff', retry_at: retryAt });
      pending = Promise.resolve().then(async () => {
        let retryHeader = null;
        try {
          const timeout = AbortSignal.timeout(10000);
          const response = await fetchImpl(OFFICIAL_STOCK_SOURCE, { headers: { Accept: 'application/json', 'User-Agent': 'RobinhoodTrenchesLocal/1.0' }, redirect: 'error', signal: signal ? AbortSignal.any([signal, timeout]) : timeout });
          if (!response.ok) { retryHeader = response.status === 429 ? response.headers?.get?.('retry-after') ?? null : null; throw new Error(`Official catalog HTTP ${response.status}`); }
          const text = await response.text();
          if (text.length > 5_000_000) throw new Error('Official catalog too large');
          const value = { schema: OFFICIAL_STOCK_SCHEMA, source: OFFICIAL_STOCK_SOURCE, fetched_at: now(), data: JSON.parse(text) };
          const parsed = validate(value);
          if (signal?.aborted) throw new Error('Official catalog refresh cancelled');
          const nextKey = contentKey(parsed.entries), changed = nextKey !== key;
          snapshot = value; entries = parsed.entries; rejectedRows = parsed.rejected_rows; key = nextKey; error = null; failures = 0; retryAt = 0;
          if (path) {
            try {
              mkdirSync(dirname(path), { recursive: true });
              writeFileSync(`${path}.tmp`, JSON.stringify(value)); renameSync(`${path}.tmp`, path); persistenceError = null;
            } catch (failure) { persistenceError = failure.message; }
          }
          return { updated: true, changed, rejected_rows: rejectedRows };
        } catch (failure) { return failed(failure.message, retryHeader); }
      }).finally(() => { pending = null; });
      return pending;
    },
  };
}
