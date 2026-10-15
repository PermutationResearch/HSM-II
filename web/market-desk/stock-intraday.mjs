// Observed tokenized-stock fills only. Missing minutes are gaps, never flat closes
// or zero-volume intervals. Each token retains at most 120 minute buckets and
// each bucket at most 11 event-time price samples; dollar totals retain all fills.
export function createIntradaySeries() {
  return { minutes: new Map(), latestMinute: -Infinity };
}

// A fill stamped later than now + FUTURE_SKEW_SECONDS is ignored: one future-dated row would otherwise advance
// latestMinute and evict the whole retained window.
export const FUTURE_SKEW_SECONDS = 60;
export function recordIntraday(series, fill, now = Math.floor(Date.now() / 1000)) {
  if (!Number.isFinite(fill.ts) || fill.ts <= 0 || fill.ts > now + FUTURE_SKEW_SECONDS) return;
  const minute = Math.floor(fill.ts / 60);
  series.latestMinute = Math.max(series.latestMinute, minute);
  const cutoff = series.latestMinute - 119;
  for (const key of series.minutes.keys()) if (key < cutoff) series.minutes.delete(key);
  if (minute < cutoff) return;
  let bucket = series.minutes.get(minute);
  if (!bucket) {
    bucket = { prices: [], usd: 0, unpriced: false, estimated: false, timestampUnknown: false };
    series.minutes.set(minute, bucket);
  }
  bucket.estimated ||= fill.ts_estimated === true;
  bucket.timestampUnknown ||= typeof fill.ts_estimated !== "boolean";
  const usd = fill.usd == null ? NaN : Number(fill.usd);
  if (Number.isFinite(usd) && usd >= 0) bucket.usd += usd;
  else bucket.unpriced = true;
  if (Number.isFinite(fill.price) && fill.price > 0) {
    bucket.prices.push({ ts: fill.ts, price: fill.price });
    // Stable sort preserves arrival order when second-resolution stamps tie;
    // ordering equal timestamps by price would bias the retained sample upward.
    bucket.prices.sort((a, b) => a.ts - b.ts);
    if (bucket.prices.length > 11) bucket.prices.shift();
  }
}

export function intradayView(series, now = Math.floor(Date.now() / 1000)) {
  const result = {
    momentum_5m_pct: null, momentum_15m_pct: null, momentum_60m_pct: null,
    volume_ratio_5m: null, volatility_1m_pct: null,
    intraday_asof: null, intraday_status: 'warming', intraday_note: 'Waiting for completed minutes with observed prices.',
    intraday_coverage_minutes: 0, intraday_price_usd: null,
  };
  if (!series || !Number.isFinite(now)) return result;
  const completedBefore = Math.floor(now / 60);
  const keys = [...series.minutes.keys()].filter((minute) => minute < completedBefore && series.minutes.get(minute).prices.length).sort((a, b) => b - a);
  if (!keys.length) return result;
  const end = keys[0];
  const last = series.minutes.get(end);
  result.intraday_asof = (end + 1) * 60;
  const segment = [];
  for (let minute = end; series.minutes.get(minute)?.prices.length; minute--) segment.push(series.minutes.get(minute));
  result.intraday_coverage_minutes = segment.length;
  const estimated = segment.some((bucket) => bucket.estimated);
  const timestampUnknown = segment.some((bucket) => bucket.timestampUnknown);
  result.intraday_note = `${segment.length} consecutive observed minute prices. ${estimated ? 'Includes estimated block timestamps.' : timestampUnknown ? 'Timestamp provenance unknown.' : 'Block timestamps observed.'} Medians use up to 11 fills per minute; coverage is not exchange-wide.`;
  // Check the newest actual price time, not the rounded bucket boundary.
  if (now - last.prices.at(-1).ts > 180) {
    result.intraday_status = 'stale';
    return result;
  }
  const median = (bucket) => {
    const prices = bucket.prices.map((sample) => sample.price).sort((a, b) => a - b);
    const middle = Math.floor(prices.length / 2);
    return prices.length % 2 ? prices[middle] : (prices[middle - 1] + prices[middle]) / 2;
  };
  const closes = segment.map(median);
  result.intraday_price_usd = closes[0];
  result.intraday_status = segment.length >= 6 ? 'ready' : 'warming';
  for (const window of [5, 15, 60]) {
    if (closes.length > window) {
      const change = (closes[0] / closes[window] - 1) * 100;
      if (Number.isFinite(change)) result[`momentum_${window}m_pct`] = change;
    }
  }
  const volumeBuckets = Array.from({ length: 10 }, (_, offset) => series.minutes.get(end - offset));
  if (volumeBuckets.every((bucket) => bucket && !bucket.unpriced && Number.isFinite(bucket.usd))) {
    const recent = volumeBuckets.slice(0, 5).reduce((sum, bucket) => sum + bucket.usd, 0);
    const prior = volumeBuckets.slice(5).reduce((sum, bucket) => sum + bucket.usd, 0);
    if (prior > 0 && Number.isFinite(recent / prior)) result.volume_ratio_5m = recent / prior;
  }
  // Sample standard deviation of up to 60 one-minute log returns, expressed
  // as percent per minute. No square-root-time or annualization assumption.
  const count = Math.min(60, closes.length - 1);
  if (count >= 15) {
    const returns = Array.from({ length: count }, (_, index) => Math.log(closes[index] / closes[index + 1]) * 100);
    const mean = returns.reduce((sum, value) => sum + value, 0) / count;
    const volatility = Math.sqrt(returns.reduce((sum, value) => sum + (value - mean) ** 2, 0) / (count - 1));
    if (Number.isFinite(volatility)) result.volatility_1m_pct = volatility;
  }
  return result;
}
