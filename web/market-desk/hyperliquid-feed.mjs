import { readCappedText } from './hyperliquid-tape.mjs';

const SOURCE = 'https://hyperliquidated.dev';
const MAX_RESPONSE_BYTES = 1_000_000;
const LANE_MAX_AGE_MS = 15 * 60_000;

function finite(value) {
  if (value === null || value === undefined || value === '') return null;
  const number = Number(value);
  return Number.isFinite(number) ? number : null;
}

function address(value) {
  return /^0x[0-9a-f]{40}$/i.test(String(value || '')) ? String(value).toLowerCase() : null;
}

function eventRow(row) {
  if (!row || row.anchored !== true || !address(row.addr) || finite(row.ts_ms) === null) return null;
  return {
    id: finite(row.id), ts_ms: finite(row.ts_ms), read_gap_s: finite(row.read_gap_s),
    addr: address(row.addr), label: String(row.label || '').slice(0, 80),
    event: String(row.event || '').slice(0, 24), coin: String(row.coin || '').slice(0, 32),
    side: String(row.side || '').slice(0, 16), delta_usd: finite(row.delta_usd),
    notional_after: finite(row.notional_after), anchored: row.anchored === true,
    wallet_stale: row.wallet_stale === true,
  };
}

function bookRow(row) {
  if (!row || !address(row.addr)) return null;
  return {
    addr: address(row.addr), label: String(row.label || '').slice(0, 80),
    tier: String(row.tier || '').slice(0, 16), gross_usd: finite(row.gross_usd),
    net_usd: finite(row.net_usd), long_usd: finite(row.long_usd), short_usd: finite(row.short_usd),
    change_1h_usd: finite(row.change_1h_usd), change_1h_span_s: finite(row.change_1h_span_s),
    read_ms: finite(row.read_ms), stale: row.stale === true,
    biggest: row.biggest && typeof row.biggest === 'object' ? {
      coin: String(row.biggest.coin || '').slice(0, 32),
      side: String(row.biggest.side || '').slice(0, 16),
      usd: finite(row.biggest.usd),
    } : null,
  };
}

export function createHyperliquidFeed({ fetchImpl = fetch, now = Date.now, cacheMs = 20_000, laneMaxAgeMs = LANE_MAX_AGE_MS } = {}) {
  // Each lane keeps its own last good value, fetch time and last error.
  const lanes = { events: null, books: null };
  let attemptedAt = null;
  let pending = null;

  async function lane(path, key, convert, maxRows) {
    const response = await fetchImpl(`${SOURCE}${path}`, {
      headers: { accept: 'application/json' }, signal: AbortSignal.timeout(7_000),
    });
    if (!response.ok) throw new Error(`source returned HTTP ${response.status}`);
    const body = JSON.parse(await readCappedText(response, MAX_RESPONSE_BYTES));
    if (!Array.isArray(body[key])) throw new Error('source response missing rows');
    return {
      rows: body[key].slice(0, maxRows).map(convert).filter(Boolean),
      source_now_ms: finite(body.now_ms), source_note: String(body.note || '').slice(0, 650),
      window: String(body.window || '').slice(0, 12),
    };
  }

  async function refresh() {
    attemptedAt = now();
    const [events, books] = await Promise.allSettled([
      lane('/api/v2/book_events?window=24h&limit=24', 'events', eventRow, 24),
      lane('/api/v2/books?limit=12', 'books', bookRow, 12),
    ]);
    for (const [key, result] of [['events', events], ['books', books]]) {
      if (result.status === 'fulfilled') lanes[key] = { value: result.value, fetched_at_ms: now(), error: null };
      else lanes[key] = { value: lanes[key]?.value ?? null, fetched_at_ms: lanes[key]?.fetched_at_ms ?? null,
        error: String(result.reason?.message || 'source unavailable').slice(0, 120) };
    }
  }

  function laneView(entry) {
    const t = now();
    const age = entry?.fetched_at_ms == null ? null : t - entry.fetched_at_ms;
    if (!entry || !entry.value || age === null || age > laneMaxAgeMs) {
      return { state: 'unavailable', rows: [], fetched_at_ms: entry?.fetched_at_ms ?? null,
        error: entry?.error || (age !== null ? 'last good read is too old to show' : 'source unavailable') };
    }
    return { state: entry.error ? 'stale' : 'current', ...entry.value, fetched_at_ms: entry.fetched_at_ms,
      ...(entry.error ? { error: entry.error } : {}) };
  }

  function snapshot() {
    const events = laneView(lanes.events);
    const books = laneView(lanes.books);
    const fetched = [events.fetched_at_ms, books.fetched_at_ms].filter(Number.isFinite);
    return {
      schema: 'hyperliquid-overview/v1', source: SOURCE, scope: 'Hyperliquid perpetuals; tracked wallets from Hyperliquidated',
      // The newest lane read that is still shown; null when neither lane has a usable read.
      fetched_at_ms: [events, books].some(l => l.state !== 'unavailable') ? Math.max(...fetched) : null,
      lane_max_age_ms: laneMaxAgeMs, events, books,
    };
  }

  return {
    async read() {
      const usable = lanes.events?.value || lanes.books?.value;
      if (!pending && (attemptedAt === null || now() - attemptedAt >= cacheMs)) pending = refresh().finally(() => { pending = null; });
      if (pending && !usable) await pending;
      return snapshot();
    },
    /** Resolves when any in-flight refresh has finished (test and shutdown seam). */
    async settled() { while (pending) await pending; },
  };
}
