// Position effect of a tape fill, read from Hyperliquid's own fill record instead of waiting for the
// source's context walker (measured ~5.5 h behind on 2026-09-30, far longer than the 15-minute tape).
// `userFillsByTime` returns each of a wallet's fills with `dir` ("Open Long", "Close Short", ...) and
// `startPosition`; a tape row is matched by trade id. Budget: Hyperliquid allows 1200 weight per IP
// per minute and this request weighs 20 plus 1 per 20 fills returned (a few fills in a 4 s window), so
// 40 lookups a minute spend roughly 840 of the 1200.
// Docs: https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/info-endpoint
//       https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/rate-limits-and-user-limits
export const VENUE = 'https://api.hyperliquid.xyz/info';
const ADDRESS = /^0x[0-9a-f]{40}$/i;
const number = value => { const n = Number(value); return Number.isFinite(n) ? n : null; };
const DUST = 1e-9;

/** Venue fill -> { bias, effect } in the page's vocabulary. Unknown directions keep the venue's own name. */
export function describeVenueFill({ dir, start_position: start, sz, closed_pnl: pnl }, coin = '') {
  const size = Math.abs(sz ?? 0), from = start ?? 0, amount = value => `${+Math.abs(value).toPrecision(6)}${coin ? ` ${coin}` : ''}`;
  const pnlText = Number.isFinite(pnl) && pnl !== 0 ? ` · PnL ${pnl > 0 ? '+' : '−'}$${Math.abs(pnl).toLocaleString('en-US', { maximumFractionDigits: 0 })}` : '';
  switch (dir) {
    case 'Open Long': return { bias: 'bullish', effect: Math.abs(from) < DUST ? `Opened long ${amount(size)}` : `Added to long → ${amount(from + size)}` };
    case 'Open Short': return { bias: 'bearish', effect: Math.abs(from) < DUST ? `Opened short ${amount(size)}` : `Added to short → ${amount(Math.abs(from) + size)}` };
    case 'Close Long': { const left = from - size; return { bias: 'long-exit', effect: `${left > DUST ? `Cut long → ${amount(left)}` : 'Closed long'}${pnlText}` }; }
    case 'Close Short': { const left = Math.abs(from) - size; return { bias: 'short-exit', effect: `${left > DUST ? `Cut short → ${amount(left)}` : 'Closed short'}${pnlText}` }; }
    case 'Long > Short': return { bias: 'bearish', effect: `Flipped long → short ${amount(size - Math.abs(from))}${pnlText}` };
    case 'Short > Long': return { bias: 'bullish', effect: `Flipped short → long ${amount(size - Math.abs(from))}${pnlText}` };
    default: return { bias: 'unclear', effect: String(dir || 'unknown').slice(0, 40) };
  }
}

// A fill can reach the tape a moment before Hyperliquid's own record, so the first retry is quick.
export function createVenueFills({ fetchImpl = fetch, now = Date.now, lookupsPerMinute = 40, retryDelaysMs = [5_000, 20_000, 60_000], maxEntries = 4_000 } = {}) {
  const byTid = new Map();
  const tokens = { left: lookupsPerMinute, refilled: now() };
  let pausedUntil = 0, pending = null, lookups = 0, error = null;

  function remember(tid, entry) {
    byTid.set(tid, entry);
    while (byTid.size > maxEntries) byTid.delete(byTid.keys().next().value);
  }

  async function lookup(addr, group) {
    const times = group.map(row => row.ts_ms);
    const response = await fetchImpl(VENUE, {
      method: 'POST', headers: { 'content-type': 'application/json' }, signal: AbortSignal.timeout(8_000),
      body: JSON.stringify({ type: 'userFillsByTime', user: addr, startTime: Math.min(...times) - 2_000, endTime: Math.max(...times) + 2_000 }),
    });
    if (response.status === 429) { pausedUntil = now() + 60_000; throw new Error('Hyperliquid rate limit; lookups paused for 60 s'); }
    if (!response.ok) throw new Error(`Hyperliquid returned HTTP ${response.status}`);
    const fills = await response.json();
    if (!Array.isArray(fills)) throw new Error('Hyperliquid response is not a fill list');
    const venue = new Map(fills.map(fill => [String(fill?.tid), fill]));
    const t = now();
    for (const row of group) {
      const fill = venue.get(row.tid);
      if (fill && typeof fill.dir === 'string') {
        remember(row.tid, { state: 'matched', dir: fill.dir.slice(0, 40), start_position: number(fill.startPosition), sz: number(fill.sz), closed_pnl: number(fill.closedPnl) });
        continue;
      }
      // Hyperliquid can lag its own tape by a moment, and keeps only a wallet's 10,000 latest fills.
      const attempts = (byTid.get(row.tid)?.attempts ?? 0) + 1;
      remember(row.tid, attempts > retryDelaysMs.length ? { state: 'not_found', attempts } : { state: 'pending', attempts, next_at: t + retryDelaysMs[attempts - 1] });
    }
  }

  async function run(rows) {
    const t = now();
    if (t < pausedUntil) return;
    // Advance the refill clock only by what was credited, so polling every 5 s keeps the fractions.
    const perLookupMs = 60_000 / lookupsPerMinute, refills = Math.floor((t - tokens.refilled) / perLookupMs);
    if (refills > 0) { tokens.left = Math.min(lookupsPerMinute, tokens.left + refills); tokens.refilled = tokens.left === lookupsPerMinute ? t : tokens.refilled + refills * perLookupMs; }
    // Newest rows first: those are what a reader is looking at.
    const due = rows.filter(row => ADDRESS.test(row.addr || '') && typeof row.tid === 'string' && !row.ts_future)
      .filter(row => { const e = byTid.get(row.tid); return !e || e.state === 'pending' && e.next_at <= t; })
      .sort((a, b) => b.ts_ms - a.ts_ms);
    const groups = new Map();
    for (const row of due) { const key = row.addr.toLowerCase(); if (!groups.has(key)) groups.set(key, []); groups.get(key).push(row); }
    for (const [addr, group] of groups) {
      if (tokens.left < 1) break;
      tokens.left--; lookups++;
      try { await lookup(addr, group); error = null; }
      catch (cause) { error = String(cause?.message || 'Hyperliquid unavailable').slice(0, 120); if (now() < pausedUntil) break; }
    }
  }

  return {
    /** Starts one background pass over the rows unless one is already running. Never throws. */
    refresh(rows = []) { if (!pending) pending = run(rows).catch(() => {}).finally(() => { pending = null; }); return pending; },
    /** Tape snapshot with each row's venue record: matched, pending lookup, or not found. */
    annotate(snapshot) {
      const rowsOut = (snapshot.rows || []).map(row => {
        const entry = byTid.get(row.tid);
        if (entry?.state === 'matched') return { ...row, venue: { state: 'matched', dir: entry.dir, start_position: entry.start_position, sz: entry.sz, closed_pnl: entry.closed_pnl, ...describeVenueFill(entry, row.coin) } };
        return { ...row, venue: { state: entry?.state === 'not_found' ? 'not_found' : 'pending' } };
      });
      return { ...snapshot, rows: rowsOut, venue: { source: VENUE, lookups_per_minute: lookupsPerMinute, lookups, error, paused_until_ms: pausedUntil > now() ? pausedUntil : null } };
    },
    async settled() { while (pending) await pending; },
  };
}
