// Is the Trenches collector still writing? The archive catch-up reads what is
// there and reports "ok" with nothing new, so it cannot tell a quiet source
// from a stopped one. On 2026-11-07 the collector died at about 21:14 and the
// monitor kept reporting the archive as ok. This reads the newest observation
// per kind in the collector's store.
//
// The collector records quotes and pools every minute around the clock,
// weekends included (a frozen weekend quote is still recorded), so a quote or
// pool older than the limit means the collector stopped writing, not that
// markets were quiet. Stock flow is reported but does not decide liveness: the
// collector saves it only after the server's 15-minute warm-up and only for
// stocks that traded in the last 15 minutes, so a quiet market writes none.

import { DatabaseSync } from 'node:sqlite';

export const HEARTBEAT_LIMITS = Object.freeze({ quote: 600, pool: 600 });
export const INFORMATIONAL_KINDS = Object.freeze(['stock_flow_15m']);

/**
 * @param {{ source: string|null, now?: number, limits?: Record<string, number>, open?: (path: string) => DatabaseSync }} options
 * @returns {{ status: 'ok'|'collector_stale'|'not_configured', source: string|null, kinds?: object, stale_kinds?: string[], note: string }}
 */
export function checkSourceHeartbeat({ source, now = Date.now() / 1000, limits = HEARTBEAT_LIMITS, informational = INFORMATIONAL_KINDS, open = path => new DatabaseSync(path, { readOnly: true }) }) {
  const note = 'Newest observation per kind in the collector store. Stale means the collector stopped writing; it records quotes and pools every minute, weekends included.';
  if (!source) return { status: 'not_configured', source: null, note };
  const db = open(source);
  try {
    const kinds = {};
    for (const [kind, limit] of Object.entries(limits)) {
      const at = db.prepare('SELECT max(observed_at) AS at FROM observations WHERE kind = ?').get(kind)?.at ?? null;
      const age = at === null ? null : Math.max(0, Math.round(now - at));
      kinds[kind] = { newest_at: at, age_seconds: age, limit_seconds: limit, status: at === null ? 'missing' : age > limit ? 'stale' : 'ok' };
    }
    const stale_kinds = Object.entries(kinds).filter(([, k]) => k.status !== 'ok').map(([kind]) => kind);
    const activity = {};
    for (const kind of informational) {
      const at = db.prepare('SELECT max(observed_at) AS at FROM observations WHERE kind = ?').get(kind)?.at ?? null;
      activity[kind] = { newest_at: at, age_seconds: at === null ? null : Math.max(0, Math.round(now - at)), note: 'written only when stocks traded; quiet is not a fault' };
    }
    return { status: stale_kinds.length ? 'collector_stale' : 'ok', source, kinds, stale_kinds, activity, note };
  } finally {
    db.close();
  }
}
