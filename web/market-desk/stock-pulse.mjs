// Rolling view of official-stock token activity and Robinhood quotes for the
// live dashboard. Everything here is derived from rows the tape already
// admitted and quotes the quote client already validated; this module never
// fetches, never turns a quote into a trade and never asserts a purpose.
//
// - Tape rows accumulate by id across refreshes, so a row that started as
//   "unknown" and later gained receipt evidence is replaced, not duplicated.
//   A swap leg seen by both the local indexer and the reference feed counts once: local rows are keyed by their
//   tx:logIndex fill id regardless of origin, and a reference row for a tx and token a local row already covers
//   is dropped (a later local row evicts the reference rows it supersedes).
// - Retention is an explicit age window and row cap, both configurable.
// - Quotes keep a bounded ring of (generated_at, underlying mid) per token.
import { createRollingWindow } from './stock-flow.mjs';
const ADDRESS = /^0x[0-9a-f]{40}$/i, HASH = /^0x[0-9a-f]{64}$/i;
// A local fill id encodes transaction hash, log index, token and side, so it identifies one swap leg whichever source reports it.
const LOCAL_FILL_ID = /^0x[0-9a-f]{64}:\d+:0x[0-9a-f]{40}:(?:buy|sell)$/i;
export const PULSE_ACTIVITIES = ['claimed', 'airdrop', 'received', 'sent', 'distributed', 'swap', 'other'];
const MECHANISMS = { 'receipt-claim': 'claim', 'receipt-fanout': 'airdrop', 'receipt-distribution': 'distribution', 'verified-swap': 'swap', 'receipt-transfer': 'transfer' };
const finite = value => typeof value === 'number' && Number.isFinite(value);
const series = row => ['claimed', 'airdrop', 'received', 'sent', 'distributed'].includes(row.activity) ? row.activity
  : ['buy', 'sell'].includes(row.activity) ? 'swap' : 'other';
const zeroed = () => Object.fromEntries(PULSE_ACTIVITIES.map(key => [key, 0]));

export function createStockPulse({ maxRows = 5000, maxAgeSeconds = 24 * 3600, quotePoints = 480, bucketSeconds = 300,
  now = () => Math.floor(Date.now() / 1000) } = {}) {
  const rows = createRollingWindow({ maxAgeSeconds, maxSize: maxRows }), quotes = new Map();
  const pairs = new Map(); // `${tx}:${token}` -> { local: Set(keys), reference: Set(keys) }
  let ingestedRows = 0, ingestedQuotes = 0, firstIngestAt = null;
  function prune(time) {
    rows.prune(time);
    if (pairs.size > 2 * maxRows + 100) {
      pairs.clear();
      for (const row of rows.values()) trackPair(row.pair, row.id, row.local);
    }
  }
  function trackPair(pair, key, local) {
    let entry = pairs.get(pair);
    if (!entry) { entry = { local: new Set(), reference: new Set() }; pairs.set(pair, entry); }
    entry[local ? 'local' : 'reference'].add(key);
    return entry;
  }
  function ingestTape(input = []) {
    const time = now();
    if (firstIngestAt === null) firstIngestAt = time;
    for (const row of Array.isArray(input) ? input : []) {
      if (!row || typeof row.id !== 'string' || !ADDRESS.test(row.token || '') || !HASH.test(row.tx || '')
        || !finite(row.ts) || row.ts <= 0 || row.ts > time + 60 || typeof row.symbol !== 'string') continue;
      const local = LOCAL_FILL_ID.test(row.id), id = local ? row.id.toLowerCase() : `${row.origin || 'unknown'}:${row.id}`;
      const pair = `${row.tx.toLowerCase()}:${row.token.toLowerCase()}`;
      const known = pairs.get(pair);
      if (!local && known && [...known.local].some(key => rows.get(key))) continue;
      if (local && known) { for (const key of known.reference) rows.delete(key); known.reference.clear(); }
      trackPair(pair, id, local);
      rows.set(id, { id, token: row.token.toLowerCase(), symbol: row.symbol.slice(0, 32), ts: row.ts, tx: row.tx.toLowerCase(),
        activity: typeof row.activity === 'string' ? row.activity : 'unknown',
        activity_evidence: typeof row.activity_evidence === 'string' ? row.activity_evidence : 'unavailable',
        usd: finite(row.usd) && row.usd >= 0 ? row.usd : null,
        recipient_count: Number.isInteger(row.recipient_count) && row.recipient_count >= 0 ? row.recipient_count : null,
        wallet: ADDRESS.test(row.wallet || '') ? row.wallet.toLowerCase() : null, origin: row.origin || 'unknown', pair, local });
      ingestedRows++;
    }
    prune(time);
  }
  function ingestQuotes(input = []) {
    const time = now();
    for (const quote of Array.isArray(input) ? input : []) {
      if (!quote || !ADDRESS.test(quote.token || '') || typeof quote.symbol !== 'string' || !finite(quote.mid) || quote.mid <= 0
        || !finite(quote.generated_at) || quote.generated_at <= 0 || quote.generated_at > time + 60) continue;
      const token = quote.token.toLowerCase();
      let ring = quotes.get(token);
      if (!ring) { ring = { symbol: quote.symbol.slice(0, 32), points: [] }; quotes.set(token, ring); }
      ring.symbol = quote.symbol.slice(0, 32);
      const last = ring.points.at(-1);
      if (last && quote.generated_at <= last[0]) continue;
      ring.points.push([quote.generated_at, quote.mid]);
      if (ring.points.length > quotePoints) ring.points.splice(0, ring.points.length - quotePoints);
      ingestedQuotes++;
    }
  }
  function view(time = now(), { maxAgeSeconds: windowSeconds = maxAgeSeconds } = {}) {
    prune(time);
    const since = time - Math.max(60, Math.min(maxAgeSeconds, Number(windowSeconds) || maxAgeSeconds));
    const list = [...rows.values()].filter(row => row.ts >= since).sort((a, b) => a.ts - b.ts || a.id.localeCompare(b.id));
    const buckets = new Map(), stocks = new Map(), batches = new Map();
    const totals = { events: list.length, counts: zeroed(), usd: zeroed(), usd_known: 0, unpriced: 0, wallets: new Set() };
    for (const row of list) {
      const key = series(row), start = Math.floor(row.ts / bucketSeconds) * bucketSeconds;
      let bucket = buckets.get(start);
      if (!bucket) { bucket = { ts: start, counts: zeroed(), usd: zeroed(), unpriced: 0 }; buckets.set(start, bucket); }
      bucket.counts[key]++; totals.counts[key]++;
      if (row.usd === null) { bucket.unpriced++; totals.unpriced++; }
      else { bucket.usd[key] += row.usd; totals.usd[key] += row.usd; totals.usd_known += row.usd; }
      if (row.wallet) totals.wallets.add(row.wallet);
      let stock = stocks.get(row.token);
      if (!stock) { stock = { token: row.token, symbol: row.symbol, events: 0, usd_estimate: 0, unpriced: 0, counts: zeroed(), wallets: new Set(), last_ts: 0 }; stocks.set(row.token, stock); }
      stock.symbol = row.symbol; stock.events++; stock.counts[key]++; stock.last_ts = Math.max(stock.last_ts, row.ts);
      if (row.usd === null) stock.unpriced++; else stock.usd_estimate += row.usd;
      if (row.wallet) stock.wallets.add(row.wallet);
      let batch = batches.get(row.tx);
      if (!batch) { batch = { tx: row.tx, ts: row.ts, mechanism: MECHANISMS[row.activity_evidence] || 'unverified', stocks: new Set(), rows: 0, recipient_count: null, usd_estimate: 0, unpriced: 0 }; batches.set(row.tx, batch); }
      batch.ts = Math.max(batch.ts, row.ts); batch.rows++; batch.stocks.add(row.symbol);
      if (row.recipient_count !== null) batch.recipient_count = Math.max(batch.recipient_count ?? 0, row.recipient_count);
      if (row.usd === null) batch.unpriced++; else batch.usd_estimate += row.usd;
      // A batch takes the strongest evidence any of its rows carries.
      const rank = ['unverified', 'transfer', 'distribution', 'airdrop', 'claim', 'swap'];
      const candidate = MECHANISMS[row.activity_evidence] || 'unverified';
      if (rank.indexOf(candidate) > rank.indexOf(batch.mechanism)) batch.mechanism = candidate;
    }
    const mechanisms = { claim: 0, airdrop: 0, distribution: 0, swap: 0, transfer: 0, unverified: 0 };
    for (const batch of batches.values()) mechanisms[batch.mechanism]++;
    const flows = new Map();
    for (const row of list) {
      const mechanism = MECHANISMS[row.activity_evidence] || 'unverified', key = `${mechanism}:${row.token}`;
      const flow = flows.get(key) || { mechanism, token: row.token, symbol: row.symbol, events: 0, wallets: new Set() };
      flow.events++; if (row.wallet) flow.wallets.add(row.wallet); flows.set(key, flow);
    }
    const quoteRows = [];
    for (const [token, ring] of quotes) {
      const points = ring.points.filter(([ts]) => ts >= since);
      if (!points.length) continue;
      const first = points[0][1], last = points.at(-1)[1];
      quoteRows.push({ token, symbol: ring.symbol, first_usd: first, last_usd: last, change_pct: first > 0 ? (last - first) / first * 100 : null,
        from_ts: points[0][0], as_of: points.at(-1)[0], points: points.length, series: points });
    }
    quoteRows.sort((a, b) => (b.change_pct ?? -Infinity) - (a.change_pct ?? -Infinity) || a.symbol.localeCompare(b.symbol));
    const withChange = quoteRows.filter(q => q.change_pct !== null && q.points >= 2);
    return {
      schema: 'stock-pulse/v1', chain_id: 4663, generated_at: time,
      window: { from: list[0]?.ts ?? null, to: list.at(-1)?.ts ?? null, since, bucket_seconds: bucketSeconds, window_seconds: time - since, max_age_seconds: maxAgeSeconds, max_rows: maxRows,
        retained_rows: list.length, ingested_rows: ingestedRows, collecting_since: firstIngestAt },
      totals: { events: totals.events, counts: totals.counts, usd: totals.usd, usd_known: totals.usd_known, unpriced: totals.unpriced, wallets: totals.wallets.size, batches: batches.size, mechanisms },
      activity: [...buckets.values()].sort((a, b) => a.ts - b.ts),
      stocks: [...stocks.values()].map(s => ({ ...s, wallets: s.wallets.size })).sort((a, b) => b.events - a.events || b.usd_estimate - a.usd_estimate || a.symbol.localeCompare(b.symbol)),
      batches: [...batches.values()].map(b => ({ ...b, stocks: [...b.stocks].sort() })).sort((a, b) => b.ts - a.ts || a.tx.localeCompare(b.tx)).slice(0, 40),
      flows: [...flows.values()].map(f => ({ ...f, wallets: f.wallets.size })).sort((a, b) => b.events - a.events || a.symbol.localeCompare(b.symbol)),
      quotes: { tracked: quoteRows.length, as_of: quoteRows.length ? Math.max(...quoteRows.map(q => q.as_of)) : null,
        span_seconds: quoteRows.length ? Math.max(...quoteRows.map(q => q.as_of - q.from_ts)) : null,
        gainers: withChange.filter(q => q.change_pct > 0).slice(0, 5),
        losers: withChange.filter(q => q.change_pct < 0).sort((a, b) => a.change_pct - b.change_pct || a.symbol.localeCompare(b.symbol)).slice(0, 5),
        ingested_points: ingestedQuotes },
      note: 'Events are retained official-stock tape rows since this server started (deduplicated by row id; receipt evidence upgrades a row in place). USD values are source or observed estimates, never verified spending. Quotes are Robinhood underlying bid/ask midpoints, not on-chain trades.',
    };
  }
  // Read-only accessors for the screener: the quote ring for one token and its tape events in a window.
  function quoteSeries(token) { const ring = quotes.get(String(token).toLowerCase()); return ring ? ring.points.map(p => [p[0], p[1]]) : []; }
  function activityCount(token, seconds = 3600, time = now()) { const t = String(token).toLowerCase(); let n = 0; for (const row of rows.values()) if (row.token === t && row.ts >= time - seconds) n++; return n; }
  return { ingestTape, ingestQuotes, view, quoteSeries, activityCount, size: () => ({ rows: rows.size, quotes: quotes.size }) };
}
