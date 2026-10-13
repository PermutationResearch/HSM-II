export const OBSERVATION_LIMIT = 30_000;
export const OBSERVATION_BUCKETS = 24;
export const OBSERVATION_RANGES = Object.freeze({ '2m': 5, '12m': 30, '1h': 150, '24h': 3600 });

const warning = /^(not a real |sold a free bag|potential honeypot|few sellers|pool drained|parked liquidity|untradeable|no market|spam$)/;
const known = /^(not a real (?:buy|sell)(?: \([a-z]+\))?|sold a free bag(?: \([a-z]+\))?|potential honeypot|few sellers|pool \d+[smhd] old|pile-in \d+|pool drained|parked liquidity|untradeable|no market|spam)$/;
const labels = (fill) => (Array.isArray(fill.flags) ? fill.flags : []).filter((flag) =>
  typeof flag === 'string' && known.test(flag)
  && (fill.origin !== 'live-rpc' || fill.label_evidence?.[flag]?.verified === true));

export function aggregateObservation(fills, options = {}, now = Math.floor(Date.now() / 1000)) {
  const range = Object.hasOwn(OBSERVATION_RANGES, options.range) ? options.range : '12m';
  const bucketSeconds = OBSERVATION_RANGES[range];
  // The axis follows wall-clock boundaries. A new trade cannot reassign an old
  // timestamp to a different bucket; only a late fill or a reorg can revise it.
  const last = Math.floor(now / bucketSeconds) * bucketSeconds + bucketSeconds;
  const first = last - OBSERVATION_BUCKETS * bucketSeconds;
  const seconds = { '1h': 3600, '24h': 86400, '7d': 604800, '30d': 2592000 }[options.window];
  const earliest = Math.max(first, seconds ? now - seconds : -Infinity);
  const sampleTimes = fills.map((fill) => fill.ts).filter((value) => typeof value === 'number' && Number.isFinite(value));
  const sampleOldest = sampleTimes.length ? Math.min(...sampleTimes) : null;
  const sampleNewest = sampleTimes.length ? Math.max(...sampleTimes) : null;
  const needle = String(options.filter || '').toLowerCase();
  const min = Number(options.minUsd) || 0;
  const max = options.maxUsd == null ? Infinity : Number(options.maxUsd);
  const minMcap = options.minMcap == null ? null : Number(options.minMcap);
  const matches = fills.filter((fill) => typeof fill.ts === 'number' && Number.isFinite(fill.ts) && fill.ts >= earliest && fill.ts < last && fill.ts <= now
    && (options.stocks || !fill.is_stock)
    && (!needle || `${fill.handle || ''} ${fill.symbol || ''}`.toLowerCase().includes(needle))
    && (!options.side || options.side === 'all' || fill.side === options.side)
    && (!options.clean || !labels(fill).some((flag) => warning.test(flag)))
    && (fill.usd ?? 0) >= min && (fill.usd ?? 0) <= max
    && (minMcap === null || typeof fill.mcap === 'number' && Number.isFinite(fill.mcap) && fill.mcap >= minMcap));
  const real = matches.filter((fill) => !labels(fill).some((flag) => flag.startsWith('not a real ')));
  const priced = real.filter((fill) => (fill.side === 'buy' || fill.side === 'sell')
    && fill.usd != null && Number.isFinite(Number(fill.usd)) && Number(fill.usd) >= 0);
  const times = priced.map((fill) => fill.ts);
  const observedFirst = times.length ? Math.min(...times) : null;
  const observedLast = times.length ? Math.max(...times) : null;
  const bins = Array.from({ length: OBSERVATION_BUCKETS }, () => ({ buy: 0, sell: 0 }));
  const sizes = Array.from({ length: 4 }, () => ({ buys: 0, sells: 0 }));
  let buy = 0, sell = 0;
  for (const fill of priced) {
    const value = Number(fill.usd);
    const side = fill.side;
    if (side === 'buy') buy += value; else sell += value;
    const index = Math.floor((fill.ts - first) / bucketSeconds);
    bins[index][side] += value;
    sizes[value < 100 ? 0 : value < 1000 ? 1 : value < 10000 ? 2 : 3][side === 'buy' ? 'buys' : 'sells']++;
  }
  return {
    source: 'canonical-capture', limit: OBSERVATION_LIMIT, sampled: fills.length,
    sample_oldest: sampleOldest, sample_newest: sampleNewest,
    matched: matches.length, priced: priced.length, unpriced: real.length - priced.length,
    excluded: matches.length - real.length, first, last,
    observed_first: observedFirst, observed_last: observedLast,
    bucket_seconds: bucketSeconds, range, buy, sell, bins, sizes,
    window: options.window || 'all', generated_at: now,
  };
}
