import { readCappedText } from './hyperliquid-tape.mjs';

const SOURCE = 'https://stats.scottphillipstrading.com/forecast/';
const MAX_BYTES = 250_000;
const REFRESH_MS = 30 * 60_000;
const RETRY_MS = 5 * 60_000;
const MAX_AGE_MS = 36 * 3_600_000;
const ROLLOVER_LAG_MS = 6 * 60_000;

const utcDay = ms => new Date(ms).toISOString().slice(0, 10);
// The source rolls over at 00:00 UTC and may take about five minutes; before 00:06 UTC the previous day's list is still current.
const sourceDay = ms => utcDay(ms - ROLLOVER_LAG_MS);

const plain = html => html.replace(/<[^>]*>/g, '').replace(/&nbsp;|&#160;/gi, ' ').trim();

export function parseForecast(html) {
  const result = {};
  for (const [direction, heading] of [['bearish', 'Bearish'], ['bullish', 'Bullish']]) {
    const section = html.match(new RegExp(`<h1\\b[^>]*>\\s*${heading}\\s*<\\/h1>[\\s\\S]*?<table\\b[^>]*>([\\s\\S]*?)<\\/table>`, 'i'));
    if (!section) throw new Error(`forecast ${direction} table missing`);
    const rows = [];
    for (const match of section[1].matchAll(/<tr\b[^>]*>([\s\S]*?)<\/tr>/gi)) {
      const cells = [...match[1].matchAll(/<td\b[^>]*>([\s\S]*?)<\/td>/gi)].map(cell => plain(cell[1]));
      if (cells.length !== 2 || !/^[A-Z0-9-]{1,40}USDT$/.test(cells[0])) continue;
      const score = Number(cells[1]);
      if (!Number.isFinite(score) || Math.abs(score) > 100 || (direction === 'bullish' && score < 0) || (direction === 'bearish' && score > 0)) continue;
      rows.push({ pair: cells[0], coin: cells[0].slice(0, -4), score });
      if (rows.length >= 50) break;
    }
    if (!rows.length) throw new Error(`forecast ${direction} rows missing`);
    result[direction] = rows;
  }
  return result;
}

function nextRollover(nowMs) {
  const dayStart = Math.floor(nowMs / 86_400_000) * 86_400_000;
  const todayReady = dayStart + 6 * 60_000;
  return nowMs < todayReady ? todayReady : todayReady + 86_400_000;
}

export function createForecastFeed({ fetchImpl = fetch, now = Date.now, maxAgeMs = MAX_AGE_MS } = {}) {
  let cached = null;
  let nextAttempt = 0;
  let pending = null;

  async function refresh() {
    const attemptAt = now();
    nextAttempt = attemptAt + RETRY_MS;
    try {
      const response = await fetchImpl(SOURCE, {
        headers: { accept: 'text/html' }, signal: AbortSignal.timeout(20_000),
      });
      if (!response.ok) throw new Error(`source returned HTTP ${response.status}`);
      const lists = parseForecast(await readCappedText(response, MAX_BYTES));
      const retrievedAt = now();
      nextAttempt = Math.min(retrievedAt + REFRESH_MS, nextRollover(retrievedAt));
      cached = { retrieved_at_ms: retrievedAt, error: null, ...lists };
    } catch (cause) {
      const error = String(cause?.message || 'source unavailable').slice(0, 120);
      cached = { ...(cached || { retrieved_at_ms: null, bullish: [], bearish: [] }), error };
    }
  }

  function snapshot() {
    const t = now();
    const base = { schema: 'daily-forecast/v1', source: SOURCE, next_refresh_at_ms: nextAttempt, max_age_ms: maxAgeMs };
    if (!cached || cached.retrieved_at_ms === null) {
      return { ...base, state: 'unavailable', error: cached?.error || 'source unavailable', retrieved_at_ms: null,
        list_day_utc: null, is_current_day: false, bullish: [], bearish: [] };
    }
    const age = t - cached.retrieved_at_ms;
    const listDay = sourceDay(cached.retrieved_at_ms);
    const common = { ...base, retrieved_at_ms: cached.retrieved_at_ms, list_day_utc: listDay, is_current_day: listDay === sourceDay(t) };
    if (age > maxAgeMs) {
      // An old list is not silently re-served as a current watch list.
      return { ...common, state: 'unavailable', is_current_day: false, bullish: [], bearish: [],
        error: cached.error || `last retrieved list is older than ${Math.round(maxAgeMs / 3_600_000)} h` };
    }
    return { ...common, state: cached.error ? 'stale' : 'current', ...(cached.error ? { error: cached.error } : {}),
      bullish: cached.bullish, bearish: cached.bearish };
  }

  return {
    async read() {
      if (!pending && (!cached || now() >= nextAttempt)) pending = refresh().finally(() => { pending = null; });
      // Only the first read waits; later reads serve the cached list while a refresh runs.
      if (pending && !cached) await pending;
      return snapshot();
    },
    /** Resolves when any in-flight refresh has finished (test and shutdown seam). */
    async settled() { while (pending) await pending; },
  };
}
