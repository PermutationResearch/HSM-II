// Point-in-time stamping (2026-11-18): when each value of a series was first public, so a study uses a value only
// from that moment on. A row's `time` is when its period starts (a UTC date, a session's open, a candle's open);
// `ends_at` is when the period ends and `available_at` when its value was first public. Nothing here reads a source.
//
// A publication rule (series/catalog.mjs gives one to every series) is one of:
//   period_end        the value is public `lag_seconds` after its period ends (a bar is known when it closes)
//   next_observation  the value is public on the date of the series' next row, `utc_seconds` into that UTC day; a
//                     business-day release therefore skips weekends and holidays without a holiday calendar
//   next_weekday      the same on the next Monday-to-Friday date, for a series that also has weekend rows
//   weekly_release    the value is public on the first `weekday` (0 Sunday … 6 Saturday) after its date
// A series is made of bars (still changing until the period ends) or of points (a fixing: final once published).
// A point seen in a read was public by then, whatever the rule says; an unfinished bar is not usable yet.
import { createHash } from 'node:crypto';

export const DAY = 86400;
const STEP = { '1h': 3600, '4h': 14400, '1d': DAY, '1wk': 7 * DAY };
const dayStart = t => Math.floor(t / DAY) * DAY;
const weekday = t => new Date(t * 1000).getUTCDay();
const nextWeekday = t => { let d = dayStart(t) + DAY; while ([0, 6].includes(weekday(d))) d += DAY; return d; };

/**
 * When the period a row covers ends. A daily row ends with its UTC day, whatever time its session opened; one that
 * opens in the last four hours of a UTC day ends with the next, because that session closes after midnight UTC
 * (measured on Yahoo, 2026-11-18: Sydney bars are stamped 23:00 UTC in its summer, Auckland 21:00 or 22:00).
 */
export function periodEnd(time, { interval = '1d', frequency = null } = {}) {
  if (frequency === 'monthly') { const d = new Date(time * 1000); return Date.UTC(d.getUTCFullYear(), d.getUTCMonth() + 1, 1) / 1000; }
  if (interval === '1d') return dayStart(time) + DAY + (time - dayStart(time) >= 20 * 3600 ? DAY : 0);
  if (interval === '1wk') return dayStart(time) + STEP[interval];
  return time + (STEP[interval] ?? DAY);
}

function ruleTime(rows, i, rule, ends) {
  const t = rows[i].time;
  switch (rule?.rule) {
    case 'next_observation': return dayStart(rows[i + 1]?.time ?? nextWeekday(t)) + (rule.utc_seconds ?? DAY);
    case 'next_weekday': return nextWeekday(t) + (rule.utc_seconds ?? DAY);
    case 'weekly_release': { let d = dayStart(t) + DAY; while (weekday(d) !== rule.weekday) d += DAY; return d + (rule.utc_seconds ?? DAY); }
    default: return ends + (rule?.lag_seconds ?? 0);
  }
}

/**
 * Rows with `ends_at` and `available_at` (Unix seconds). `seenAt` is when a row was first read: one time for a live
 * read, or a function of the row for stored rows. `available_at` never decreases down the series.
 */
export function stamp(rows, { publication = null, observation = 'bar', interval = '1d', frequency = null, seenAt = null } = {}) {
  let latest = -Infinity;
  return rows.map((row, i) => {
    const ends = periodEnd(row.time, { interval, frequency }), seen = typeof seenAt === 'function' ? seenAt(row) : seenAt;
    let at = ruleTime(rows, i, publication, ends);
    if (observation === 'point' && Number.isFinite(seen)) at = Math.min(at, seen);
    latest = Math.max(latest, at);
    return { ...row, ends_at: ends, available_at: latest };
  });
}

/** The rows whose value was public at `at` (Unix seconds): drops unfinished bars and values not yet released. */
export const usable = (rows, at) => rows.filter(r => !Number.isFinite(r.available_at) || r.available_at <= at);

/**
 * For each row, the index of the first row at or after it by whose end the row's value is public. A bar known at its
 * own close gives i; a value released the next business day gives i + 1. Rows without stamps give i. A value not
 * public by the end of the last row gives rows.length.
 */
export function knownIndex(rows) {
  const out = new Array(rows.length);
  let k = 0;
  for (let i = 0; i < rows.length; i += 1) {
    const at = rows[i].available_at;
    if (k < i) k = i;
    if (Number.isFinite(at)) while (k < rows.length && Number.isFinite(rows[k].ends_at) && rows[k].ends_at < at) k += 1;
    out[i] = k;
  }
  return out;
}

/** The latest row public at `at`, or null. Rows must be stamped. */
export function asOf(rows, at) {
  let lo = 0, hi = rows.length - 1, found = null;
  while (lo <= hi) { const mid = (lo + hi) >> 1; if (rows[mid].available_at <= at) { found = rows[mid]; lo = mid + 1; } else hi = mid - 1; }
  return found;
}

/** For each time in `times` (ascending), the latest row of `rows` public by then, or null: joins one series onto another's decision times. */
export function alignAsOf(times, rows) {
  let j = -1;
  return times.map(t => { while (j + 1 < rows.length && rows[j + 1].available_at <= t) j += 1; return j >= 0 ? rows[j] : null; });
}

/** SHA-256 over the rows' values in a fixed order, so the same data always has the same hash whatever the transport. */
export function contentHash(rows) {
  const hash = createHash('sha256');
  for (const r of rows) hash.update(`${r.time},${r.open ?? ''},${r.high ?? ''},${r.low ?? ''},${r.close},${r.volume ?? ''}\n`);
  return hash.digest('hex');
}
