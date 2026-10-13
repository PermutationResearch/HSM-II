// Live tape activity and confirmed wallet accounting have different scopes.
// Count recent observed swap legs regardless of safe/finalized status; these
// are neither settled wallet trades nor a claim of complete chain volume.
const finite = (value) => typeof value === 'number' && Number.isFinite(value);
const validPrice = (value) => finite(value) && value >= 0;

export function summarizeLiveActivity(fills, {
  nowSeconds = Math.floor(Date.now() / 1000), windowSeconds = 300, retainedLimit = null,
} = {}) {
  if (!Array.isArray(fills)) throw new TypeError('fills must be an array');
  if (!finite(nowSeconds) || nowSeconds < 0) throw new RangeError('nowSeconds must be a nonnegative finite timestamp');
  if (!finite(windowSeconds) || windowSeconds <= 0) throw new RangeError('windowSeconds must be a positive finite duration');
  if (retainedLimit !== null && (!Number.isSafeInteger(retainedLimit) || retainedLimit < 1)) throw new RangeError('retainedLimit must be a positive integer or null');
  const from = nowSeconds - windowSeconds;
  const unique = new Map();
  for (const fill of fills) {
    if (!fill || fill.origin !== 'live-rpc' || fill.removed === true || fill.canonicality === 'orphaned'
      || !['buy', 'sell'].includes(fill.side) || !finite(fill.ts) || fill.ts < from || fill.ts > nowSeconds
      || typeof fill.id !== 'string' || !fill.id) continue;
    if (!unique.has(fill.id)) unique.set(fill.id, fill);
  }
  const observed = [...unique.values()];
  let buys = 0, sells = 0, knownUsd = 0, unpriced = 0, oldest = null, newest = null;
  const transactions = new Set();
  for (const fill of observed) {
    if (fill.side === 'buy') buys++; else sells++;
    if (validPrice(fill.usd)) knownUsd += fill.usd; else unpriced++;
    if (typeof fill.tx === 'string' && fill.tx) transactions.add(fill.tx.toLowerCase());
    oldest = oldest === null ? fill.ts : Math.min(oldest, fill.ts);
    newest = newest === null ? fill.ts : Math.max(newest, fill.ts);
  }
  const knownVolume = finite(knownUsd) ? knownUsd : null;
  return {
    schema: 'live-activity/v1', scope: 'observed_swap_legs',
    from_ts: from, to_ts: nowSeconds, window_seconds: windowSeconds,
    swaps: observed.length, buys, sells, transactions: transactions.size,
    verified_pool_swaps: observed.filter((fill) => fill.pool_verified === true).length,
    provisional_swaps: observed.filter((fill) => fill.pool_verified !== true).length,
    priced_swaps: observed.length - unpriced, unpriced_swaps: unpriced,
    known_volume_usd: knownVolume,
    volume_usd: observed.length > 0 && unpriced === 0 ? knownVolume : null,
    oldest_ts: oldest, newest_ts: newest,
    observed_span_seconds: oldest === null ? 0 : newest - oldest,
    window_complete: false, coverage: 'retained_observations',
    buffer_at_limit: retainedLimit === null ? null : fills.length >= retainedLimit,
    note: 'Retained observations include unconfirmed swaps and provisional pools awaiting authentication. Routed transactions may contain several swap legs. This is not complete chain volume or confirmed wallet accounting.',
  };
}
