const SOURCE = 'https://hyperliquidated.dev';
const MAX_BYTES = 1_000_000;
const MAX_ROWS = 400;
const PAGE_SIZE = 500;
const MIN_USD = 10_000;
const POLL_MS = 3_000;
const START_LOOKBACK_MS = 15 * 60_000;
const MAX_PAGES = 4;
const TRAILING_MS = 2 * 60_000;
const FUTURE_TOLERANCE_MS = 60_000;
const QUIET_AFTER_MS = 120_000;
const FRESH_FETCH_MS = 30_000;

/** Reads a response body with a hard byte cap; aborts the stream as soon as the cap is exceeded. */
export async function readCappedText(response, maxBytes) {
  const declared = Number(response.headers?.get?.('content-length') || 0);
  if (declared > maxBytes) {
    try { await response.body?.cancel(); } catch { /* already closed */ }
    throw new Error('source response too large');
  }
  const stream = response.body;
  if (!stream?.getReader) {
    const text = await response.text();
    if (Buffer.byteLength(text) > maxBytes) throw new Error('source response too large');
    return text;
  }
  const reader = stream.getReader();
  const chunks = [];
  let total = 0;
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      total += value.byteLength;
      if (total > maxBytes) {
        await reader.cancel().catch(() => {});
        throw new Error('source response too large');
      }
      chunks.push(value);
    }
  } finally {
    reader.releaseLock();
  }
  return new TextDecoder().decode(Buffer.concat(chunks));
}

const finite = value => value === null || value === undefined || value === '' ? null
  : Number.isFinite(Number(value)) ? Number(value) : null;
const string = (value, max = 80) => value == null ? '' : String(value).slice(0, max);
const address = value => /^0x[0-9a-f]{40}$/i.test(String(value || '')) ? String(value).toLowerCase() : null;
const tradeId = value => /^\d{1,20}$/.test(String(value ?? '')) ? String(value) : null;
const compareTid = (a, b) => { const x = BigInt(a); const y = BigInt(b); return x > y ? 1 : x < y ? -1 : 0; };
// A row stamped in the future keeps its reported time but sorts by when this server first saw it.
const sortKey = row => row.ts_future ? row.first_seen_ms : row.ts_ms;

function normalize(row, nowMs) {
  const tid = tradeId(row?.tid);
  const ts = finite(row?.ts_ms);
  const addr = address(row?.addr);
  const usd = finite(row?.usd);
  if (!tid || !ts || !addr || !['buy', 'sell'].includes(row.side) || !row.coin || usd === null || usd < MIN_USD) return null;
  return {
    tid, ts_ms: ts, coin: string(row.coin, 32), side: row.side, px: finite(row.px),
    sz: finite(row.sz), usd, addr, label: string(row.label), tier: string(row.tier, 16),
    bot: row.bot === true, kind: string(row.kind, 24) || null,
    effect: string(row.effect, 120) || null, pos_after_usd: finite(row.pos_after_usd),
    anchor_state: ['anchored', 'inferred', 'anchoring'].includes(row.anchor_state) ? row.anchor_state : 'anchoring',
    ts_future: ts > nowMs + FUTURE_TOLERANCE_MS,
    first_seen_ms: nowMs,
  };
}

export function createHyperliquidTape({ fetchImpl = fetch, now = Date.now, pollMs = POLL_MS } = {}) {
  const byTid = new Map();
  let rows = [];
  let cursor = null;
  let lastAttempt = null;
  let lastSuccess = null;
  let error = null;
  let more = false;
  let pending = null;
  let restart = null;

  async function fetchPage(from) {
    const query = new URLSearchParams({
      after_ts_ms: String(from.after_ts_ms), after_tid: from.after_tid,
      limit: String(PAGE_SIZE), min_usd: String(MIN_USD), wait: '0',
    });
    const response = await fetchImpl(`${SOURCE}/api/v2/tape?${query}`, {
      headers: { accept: 'application/json' }, signal: AbortSignal.timeout(8_000),
    });
    if (!response.ok) throw new Error(`source returned HTTP ${response.status}`);
    const body = JSON.parse(await readCappedText(response, MAX_BYTES));
    if (!Array.isArray(body.rows)) throw new Error('source response missing cursor or rows');
    return body;
  }

  const parseNext = body => {
    if (!body.next || !tradeId(body.next.after_tid) || !Number.isFinite(Number(body.next.after_ts_ms))) {
      throw new Error('source response missing cursor or rows');
    }
    return { after_ts_ms: Number(body.next.after_ts_ms), after_tid: tradeId(body.next.after_tid) };
  };

  // Upsert by tid: a later copy of a fill replaces the earlier one, except that a still-anchoring copy
  // never downgrades a fill the source already anchored or inferred.
  function ingest(sourceRows, nowMs) {
    for (const sourceRow of sourceRows) {
      const row = normalize(sourceRow, nowMs);
      if (!row) continue;
      const existing = byTid.get(row.tid);
      if (existing) {
        if (existing.anchor_state !== 'anchoring' && row.anchor_state === 'anchoring') continue;
        row.first_seen_ms = existing.first_seen_ms;
        row.ts_future = row.ts_ms > row.first_seen_ms + FUTURE_TOLERANCE_MS;
      }
      byTid.set(row.tid, row);
    }
    rows = [...byTid.values()].sort((a, b) => sortKey(b) - sortKey(a) || compareTid(b.tid, a.tid)).slice(0, MAX_ROWS);
    const keep = new Set(rows.map(row => row.tid));
    for (const tid of [...byTid.keys()]) if (!keep.has(tid)) byTid.delete(tid);
  }

  async function refresh() {
    const started = now();
    lastAttempt = started;
    try {
      if (cursor === null) cursor = { after_ts_ms: started - START_LOOKBACK_MS, after_tid: '0' };
      else if (started - cursor.after_ts_ms > START_LOOKBACK_MS) {
        // Polling is driven by readers, so an idle server leaves the cursor frozen. Drop the stale gap
        // honestly instead of paging through it, and say so.
        restart = { at_ms: started, reason: 'stale_cursor', skipped_gap_ms: started - START_LOOKBACK_MS - cursor.after_ts_ms };
        cursor = { after_ts_ms: started - START_LOOKBACK_MS, after_tid: '0' };
        more = false;
      }
      let pages = 0;
      do {
        const body = await fetchPage(cursor);
        const next = parseNext(body);
        if (next.after_ts_ms < cursor.after_ts_ms
          || (next.after_ts_ms === cursor.after_ts_ms && compareTid(next.after_tid, cursor.after_tid) < 0)) {
          restart = { at_ms: now(), reason: 'cursor_backwards', skipped_gap_ms: null };
          cursor = { after_ts_ms: now() - START_LOOKBACK_MS, after_tid: '0' };
          byTid.clear();
          rows = [];
          more = false;
          throw new Error('source cursor moved backwards; tape restarted');
        }
        ingest(body.rows, now());
        cursor = next;
        more = body.more === true;
        lastSuccess = now();
        error = null;
        pages++;
      } while (more && pages < MAX_PAGES);

      // Rows first seen as 'anchoring' may be re-sent with their position effect later. Re-query a short
      // trailing window, at most once per refresh, and only while an anchoring row is still inside it.
      const trailingFrom = now() - TRAILING_MS;
      if (cursor.after_ts_ms >= trailingFrom && rows.some(row => row.anchor_state === 'anchoring' && row.ts_ms >= trailingFrom)) {
        try {
          const body = await fetchPage({ after_ts_ms: trailingFrom, after_tid: '0' });
          ingest(body.rows, now());
        } catch { /* the main poll succeeded; unresolved rows simply stay labelled as not yet reported */ }
      }
    } catch (cause) {
      error = String(cause?.message || 'source unavailable').slice(0, 120);
    }
  }

  function snapshot() {
    const t = now();
    const shown = rows.filter(row => !row.ts_future);
    const newest = shown[0]?.ts_ms ?? null;
    const age = newest === null ? null : Math.max(0, t - newest);
    const fetchAge = lastSuccess === null ? null : t - lastSuccess;
    let state;
    if (lastSuccess === null) state = error ? 'unavailable' : 'loading';
    else if (error) state = rows.length ? 'stale' : 'unavailable';
    else if (more) state = 'catching_up';
    else if (!rows.length) state = 'empty';
    else if (fetchAge > FRESH_FETCH_MS + pollMs) state = 'stale';
    else state = age !== null && age > QUIET_AFTER_MS ? 'quiet' : 'current';
    return {
      schema: 'hyperliquid-tape/v1', source: SOURCE,
      scope: `Fills reported by Hyperliquidated of at least $${MIN_USD.toLocaleString('en-US')}; coverage is the source's and is not verified here as market-wide`,
      min_usd: MIN_USD, max_rows: MAX_ROWS, lookback_ms: START_LOOKBACK_MS,
      fetched_at_ms: lastSuccess, last_attempt_ms: lastAttempt, latest_fill_ms: newest,
      skipped_gap_ms: restart?.skipped_gap_ms ?? null, restarted_at_ms: restart?.at_ms ?? null,
      restart_reason: restart?.reason ?? null,
      state, error, more, rows,
    };
  }

  return {
    async read() {
      if (!pending && (lastAttempt === null || now() - lastAttempt >= pollMs)) pending = refresh().finally(() => { pending = null; });
      // Only the very first read waits; afterwards the cached snapshot is served while a refresh runs.
      if (pending && lastSuccess === null) await pending;
      return snapshot();
    },
    /** Resolves when any in-flight refresh has finished (test and shutdown seam). */
    async settled() { while (pending) await pending; },
  };
}
