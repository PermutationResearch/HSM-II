import { buildTraderAccounting } from './trader-accounting.mjs';
import { canonicality } from './finality.mjs';

// A row revision is the caller's contract: bump it for additions, removals and
// evidence edits. Clock movement alone must not replay the historical FIFO.
export function createAccountingProjection() {
  let historical = null, payload = null, lastRevision, lastMaxFills, lastAvailability;
  let previousFrontier = -Infinity, previousFinalized = -Infinity, nextPending = Infinity;
  let eligibleRecent = [], lastNow = -Infinity, nextExpiry = -Infinity;
  let historicalBuilds = 0, windowBuilds = 0;
  const tagNumber = tag => tag && Number.isFinite(Number(tag.number)) ? Number(tag.number) : -Infinity;

  function read({ fills, revision, watermarks, now, maxFills = 50000 }) {
    if (!Number.isFinite(now)) throw new TypeError('Accounting projection needs a finite Unix timestamp');
    const safe = tagNumber(watermarks?.safe), finalized = tagNumber(watermarks?.finalized);
    const frontier = Math.max(safe, finalized);
    const availability = `${Boolean(watermarks)}:${Boolean(watermarks?.safe)}:${Boolean(watermarks?.finalized)}`;
    const rebuild = !historical || revision !== lastRevision || maxFills !== lastMaxFills
      || availability !== lastAvailability || frontier < previousFrontier || finalized < previousFinalized
      || frontier >= nextPending;
    if (rebuild) {
      nextPending = Infinity;
      const rows = [];
      for (const fill of fills) {
        const state = watermarks ? canonicality(fill.block, watermarks) : fill.canonicality;
        rows.push(state === fill.canonicality ? fill : { ...fill, canonicality: state });
        const block = Number(fill.block);
        if (Number.isFinite(block) && block > frontier) nextPending = Math.min(nextPending, block);
      }
      historical = buildTraderAccounting(rows, { maxFills, historyComplete: false });
      historical.schema = 'trader-accounting/v1';
      historical.coverage.retained_limit = maxFills;
      historical.coverage.observation_window_limited = true;
      eligibleRecent = rows.filter(fill => fill.pool_verified && fill.wallet_settlement_verified && ['safe', 'finalized'].includes(fill.canonicality));
      lastRevision = revision; lastMaxFills = maxFills; lastAvailability = availability;
      historicalBuilds++;
    } else if (finalized !== previousFinalized) {
      // Safe -> finalized changes presentation, not which lots FIFO accepts.
      // Closed rows belong to this projection, so updating them also refreshes
      // overview.biggest_win, which references one of these same rows.
      for (const row of historical.closed) row.canonicality = canonicality(row.block, watermarks);
      const biggest = historical.overview.biggest_buy;
      if (biggest) {
        const state = canonicality(biggest.block, watermarks);
        if (state !== biggest.canonicality) historical.overview.biggest_buy = { ...biggest, canonicality: state };
      }
      payload = null;
    }
    previousFrontier = frontier; previousFinalized = finalized;
    if (rebuild || now > nextExpiry || now < lastNow) {
      let buys = 0, sells = 0, volume = 0, unpriced = false;
      nextExpiry = Infinity;
      for (const fill of eligibleRecent) {
        if (!(fill.ts >= now - 300)) continue;
        buys += fill.side === 'buy' ? 1 : 0;
        sells += fill.side === 'sell' ? 1 : 0;
        if (!Number.isFinite(fill.usd)) unpriced = true;
        else volume += fill.usd;
        nextExpiry = Math.min(nextExpiry, Number(fill.ts) + 300);
      }
      historical.overview.last_5m = { buys, sells, volume: unpriced ? null : volume };
      payload = null;
      windowBuilds++;
    }
    lastNow = now;
    // Shallow envelopes protect a previously returned recent-window value;
    // cached historical arrays are borrowed read-only by API serializers.
    payload ??= { ...historical, overview: { ...historical.overview } };
    return payload;
  }
  return { read, stats: () => ({ historical_builds: historicalBuilds, window_builds: windowBuilds }) };
}
