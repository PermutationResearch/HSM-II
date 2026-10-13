// Public Robinhood quotes are underlying-equity bid/ask, not observed onchain fills.
import { authenticatedIssuer } from './official-stocks.mjs';
export const STOCK_QUOTE_SOURCE = 'https://api.robinhood.com/rhj/prices';
export const STOCK_QUOTE_MAX_AGE = 120;
// The catalog polls every 240 s; one failed poll must not drop token conversion, so metadata may be up to 15 minutes old.
export const MULTIPLIER_MAX_CATALOG_AGE = 900;
const numeric = value => typeof value === 'string' && /^\d+(\.\d+)?$/.test(value) && Number.isFinite(Number(value)) && Number(value) > 0 ? Number(value) : null;

/**
 * Shares-per-token conversion from the official catalog entry, shared by quotes and the oracle so both convert alike.
 * `asOf` is the timestamp of the price being converted: a corporate action already effective at then (or now) blocks it.
 * Returns { multiplier, status } with status available | multiplier_unavailable | catalog_stale | corporate_action_pending.
 */
export function tokenMultiplier(issuer, { now, asOf = now } = {}) {
  const multiplier = numeric(issuer?.current_multiplier);
  if (multiplier === null) return { multiplier: null, status: 'multiplier_unavailable' };
  const pendingEffective = Date.parse(issuer.pending_multiplier_effective_time) / 1000;
  const pendingChange = Boolean(issuer.pending_multiplier)
    && (!Number.isFinite(pendingEffective) || pendingEffective <= Math.max(now, asOf));
  if (pendingChange) return { multiplier: null, status: 'corporate_action_pending' };
  if (!Number.isFinite(issuer.fetched_at) || now - issuer.fetched_at > MULTIPLIER_MAX_CATALOG_AGE) return { multiplier: null, status: 'catalog_stale' };
  return { multiplier, status: 'available' };
}

function parseQuote(body, issuer, now) {
  if (!Array.isArray(body?.quotes)) throw new Error('Invalid quote response');
  const matches = body.quotes.filter(q => q?.tokenSymbol === issuer.symbol && q.deployments?.some(d =>
    d.chainId === issuer.chain_id && String(d.contractAddress).toLowerCase() === issuer.address));
  if (matches.length !== 1) throw new Error('No unique official deployment quote');
  const row = matches[0], bid = numeric(row.bid), ask = numeric(row.ask), generated = Date.parse(row.generatedAt) / 1000;
  if (row.currency !== 'USD' || bid === null || ask === null || bid > ask || !Number.isFinite(generated)
    || generated <= 0 || generated > now + 60 || typeof row.isTradingHalt !== 'boolean') throw new Error('Invalid quote values');
  return { bid, ask, mid: bid + (ask - bid) / 2, generated_at: generated,
    fetched_at: now, halted: row.isTradingHalt, source: STOCK_QUOTE_SOURCE };
}

/** refresh() joins all work; get() never turns a quote into a trade. Times are Unix seconds. */
export function createStockQuoteClient({ issuers, now = () => Date.now() / 1000,
  fetchImpl = (...args) => fetch(...args), signal,
  refreshSeconds = 30, maxAgeSeconds = STOCK_QUOTE_MAX_AGE } = {}) {
  if (typeof issuers !== 'function') throw new TypeError('issuers callback is required');
  const quotes = new Map(), errors = new Map(), invalidQuotes = new Set();
  let pending = null, error = null, lastCompletedAt = null, queued = 0, completed = 0;
  let cooldownUntil = 0, lastAttemptAt = -Infinity;
  const verified = () => issuers().filter(entry => authenticatedIssuer(entry.address, entry, now()));
  function get(token) {
    const address = String(token).toLowerCase(), issuer = verified().find(entry => entry.address === address);
    const quote = quotes.get(address);
    const base = { status: issuer ? 'pending' : 'unverified', source: STOCK_QUOTE_SOURCE, currency: 'USD',
      underlying_mid_usd: null, underlying_bid_usd: null, underlying_ask_usd: null,
      token_mid_usd: null, token_bid_usd: null, token_ask_usd: null, generated_at: null, fetched_at: null,
      age_seconds: null, last_underlying_mid_usd: null, is_trading_halt: null, error: errors.get(address) || null };
    if (!issuer) return base;
    if (!quote) return { ...base, status: errors.has(address) ? 'unavailable' : 'pending' };
    const age = Math.max(0, now() - quote.generated_at);
    const stale = age > maxAgeSeconds;
    const usable = !stale && !quote.halted && !invalidQuotes.has(address);
    const conversion = tokenMultiplier(issuer, { now: now(), asOf: quote.generated_at });
    const multiplier = conversion.multiplier;
    const canConvert = usable && multiplier !== null && Number.isFinite(quote.ask * multiplier);
    return { ...base, status: stale ? 'stale' : invalidQuotes.has(address) ? 'unavailable' : quote.halted ? 'halted' : 'available', source: quote.source,
      generated_at: quote.generated_at, fetched_at: quote.fetched_at, age_seconds: age, is_trading_halt: quote.halted,
      last_underlying_mid_usd: quote.mid, underlying_mid_usd: usable ? quote.mid : null,
      underlying_bid_usd: usable ? quote.bid : null, underlying_ask_usd: usable ? quote.ask : null,
      token_mid_usd: canConvert ? quote.mid * multiplier : null,
      token_bid_usd: canConvert ? quote.bid * multiplier : null, token_ask_usd: canConvert ? quote.ask * multiplier : null,
      current_multiplier: canConvert ? multiplier : null, multiplier_fetched_at: issuer.fetched_at,
      token_conversion_status: canConvert ? 'available' : !usable ? 'quote_unavailable' : conversion.status === 'available' ? 'multiplier_unavailable' : conversion.status };
  }
  return {
    get,
    status() {
      const entries = verified(), counts = {};
      for (const issuer of entries) { const state = get(issuer.address).status; counts[state] = (counts[state] || 0) + 1; }
      return { source: STOCK_QUOTE_SOURCE, refreshing: Boolean(pending), queued, completed,
        verified_contracts: entries.length, available: counts.available || 0, stale: counts.stale || 0,
        unavailable: counts.unavailable || 0, halted: counts.halted || 0, pending: counts.pending || 0,
        last_completed_at: lastCompletedAt, max_age_seconds: maxAgeSeconds, retry_at: cooldownUntil > now() ? cooldownUntil : null, error };
    },
    refresh() {
      if (pending) return pending;
      pending = Promise.resolve().then(async () => {
        if (signal?.aborted || cooldownUntil > now() || now() - lastAttemptAt < refreshSeconds) return false;
        const targets = verified();
        queued = targets.length; completed = 0;
        if (!targets.length) return true;
        error = null; lastAttemptAt = now();
        try {
          const timeout = AbortSignal.timeout(10000);
          const response = await fetchImpl(STOCK_QUOTE_SOURCE, {
            headers: { Accept: 'application/json', 'User-Agent': 'RobinhoodTrenchesLocal/1.0' }, redirect: 'error',
            signal: signal ? AbortSignal.any([signal, timeout]) : timeout });
          if (response.status === 429) {
            const retry = response.headers?.get?.('retry-after');
            const seconds = /^\d+$/.test(retry || '') ? Number(retry) : (Date.parse(retry) / 1000 - now());
            cooldownUntil = now() + Math.min(300, Math.max(15, Number.isFinite(seconds) ? seconds : 15));
          }
          if (!response.ok) throw new Error(`Robinhood quote HTTP ${response.status}`);
          const text = await response.text();
          if (text.length > 5_000_000) throw new Error('Quote response too large');
          const body = JSON.parse(text);
          if (!Array.isArray(body?.quotes) || !body.quotes.length || body.quotes.length > 10000) throw new Error('Invalid or empty quote response');
          signal?.throwIfAborted();
          const fetchedAt = now();
          for (const issuer of targets) {
            try {
              const parsed = parseQuote(body, issuer, fetchedAt);
              if (!quotes.has(issuer.address) || parsed.generated_at >= quotes.get(issuer.address).generated_at) quotes.set(issuer.address, parsed);
              errors.delete(issuer.address); invalidQuotes.delete(issuer.address);
            } catch (failure) { errors.set(issuer.address, failure.message); invalidQuotes.add(issuer.address); error = failure.message; }
            completed++;
          }
        } catch (failure) {
          error = failure.message;
          for (const issuer of targets) errors.set(issuer.address, failure.message);
        }
        lastCompletedAt = now();
        return !error && !signal?.aborted;
      }).finally(() => { pending = null; });
      return pending;
    },
  };
}
