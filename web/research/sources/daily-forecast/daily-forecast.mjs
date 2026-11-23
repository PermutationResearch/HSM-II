// The day's bullish and bearish crypto lists (scores such as +20 and -20) that the Robinhood Trenches desk server
// scrapes from a public third-party forecast page (forecast-feed.mjs, /api/hyperliquid/forecast). Read from the local
// desk server only; nothing here contacts the third party. Third-party opinion, not a signal from this desk.
export const FORECAST_SCHEMA = 'daily-forecast/v1';
const MAX_BYTES = 200_000;

export function forecastUrl(base = process.env.MARKET_DESK_TRENCHES_URL || 'http://127.0.0.1:8123') {
  const url = new URL('/api/hyperliquid/forecast', base);
  if (!['127.0.0.1', 'localhost', '::1', '[::1]'].includes(url.hostname)) throw new Error('The forecast is read from the local desk server only');
  return url;
}

const row = r => ({ pair: String(r?.pair ?? '').slice(0, 40), coin: String(r?.coin ?? '').slice(0, 30), score: Number(r?.score) });

/** Reads and checks the desk server's daily forecast. */
export async function readDailyForecast({ base, fetchImpl = fetch, timeoutMs = 5000, now = Date.now } = {}) {
  const response = await fetchImpl(forecastUrl(base), { signal: AbortSignal.timeout(timeoutMs), headers: { accept: 'application/json' } });
  if (!response.ok) throw new Error(`The desk server's forecast is unavailable (HTTP ${response.status}); is com.market-desk.trenches-server running?`);
  const text = await response.text();
  if (text.length > MAX_BYTES) throw new Error('The forecast response is larger than expected');
  const data = JSON.parse(text);
  if (data?.schema !== FORECAST_SCHEMA || !Array.isArray(data.bullish) || !Array.isArray(data.bearish)) throw new Error('The desk server returned an unexpected forecast shape');
  const valid = r => r.pair && Number.isFinite(r.score) && Math.abs(r.score) <= 100;
  const bullish = data.bullish.map(row).filter(r => valid(r) && r.score >= 0).slice(0, 50);
  const bearish = data.bearish.map(row).filter(r => valid(r) && r.score <= 0).slice(0, 50);
  const ageMs = Number.isFinite(data.retrieved_at_ms) ? now() - data.retrieved_at_ms : null;
  return {
    kind: 'daily_forecast', schema: FORECAST_SCHEMA, source: data.source, list_day_utc: data.list_day_utc ?? null,
    state: typeof data.state === 'string' ? data.state : 'unknown', is_current_day: data.is_current_day === true,
    retrieved_at_ms: Number.isFinite(data.retrieved_at_ms) ? data.retrieved_at_ms : null, age_ms: ageMs,
    next_refresh_at_ms: Number.isFinite(data.next_refresh_at_ms) ? data.next_refresh_at_ms : null,
    bullish, bearish,
    note: 'Third-party daily forecast scraped by the Robinhood Trenches desk server from a public page; opinion, not a signal from this desk. Pairs are quoted against USDT on the source; scores are the source\'s own scale.',
  };
}
