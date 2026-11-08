// Per-trigger reputation (2026-11-08). Every hit of a trigger (a watch alert, a screener crossing) is recorded with
// the definition it fired under, frozen at that moment: the direction it points, the horizon and the cost a move must
// clear. After the horizon the hit is graded on prices published after it: the close of the minute holding the hit
// and the close of the minute holding hit + horizon, or, for a measurement with no price history, a live reading taken
// within tolerance of the horizon (later than that, the hit is recorded as missed, never graded on the wrong price).
// A hit that starts while an earlier hit of the same trigger on the same reference is still open overlaps it and is
// kept but not counted, so one move is not scored several times. Reputation is per trigger: graded hits, hit rate with
// a Wilson interval, and the base rate (how often the same move cleared the cost over the reference's recent history).
// State lives in <home>/triggers.sqlite.
import { chmodSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { randomUUID } from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';

const round = (v, d = 4) => (Number.isFinite(v) ? Math.round(v * 10 ** d) / 10 ** d : null);

/** 95% Wilson interval for k hits in n trials. */
export function wilson(k, n, z = 1.96) {
  if (!(n > 0)) return null;
  const p = k / n, d = 1 + z * z / n, c = (p + z * z / (2 * n)) / d, h = (z * Math.sqrt(p * (1 - p) / n + z * z / (4 * n * n))) / d;
  return [round(Math.max(0, c - h)), round(Math.min(1, c + h))];
}

/** The graded outcome of one hit: the signed move and whether it cleared the cost in the direction the trigger points. */
export function gradeMove({ entry, exit, direction, cost_bps }) {
  if (!(entry > 0) || !Number.isFinite(exit)) return null;
  const move = (exit / entry - 1) * Math.sign(direction);
  return { move: round(move, 6), hit: move > cost_bps / 10_000 };
}

/** The fraction of past horizon-long moves in `direction` that cleared the cost, from closes spaced one horizon apart. */
export function baseRateFrom(closes, { direction, cost_bps }) {
  const moves = [];
  for (let i = 1; i < closes.length; i++) if (closes[i - 1] > 0 && Number.isFinite(closes[i])) moves.push((closes[i] / closes[i - 1] - 1) * Math.sign(direction));
  return moves.length >= 20 ? { rate: round(moves.filter(m => m > cost_bps / 10_000).length / moves.length), windows: moves.length } : null;
}

/**
 * @param {object} o
 * @param {string} o.home
 * @param {(ref: object, at: number) => Promise<number|null>} o.priceAt price of a reference at a past second, or null
 * @param {(ref: object) => Promise<number|null>} [o.live] live reading of a reference with no price history
 * @param {(ref: object, horizonMinutes: number) => Promise<number[]|null>} [o.history] closes one horizon apart
 */
export function createTriggerReputation({ home, priceAt, live = async () => null, history = async () => null, now = () => Date.now(), toleranceShare = 0.25 }) {
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const path = join(home, 'triggers.sqlite'), db = new DatabaseSync(path);
  chmodSync(path, 0o600);
  db.exec(`CREATE TABLE IF NOT EXISTS trigger_hits (id TEXT PRIMARY KEY, trigger TEXT NOT NULL, source TEXT NOT NULL, source_id TEXT, ref TEXT NOT NULL, ref_key TEXT NOT NULL,
      direction INTEGER NOT NULL, horizon_minutes INTEGER NOT NULL, cost_bps REAL NOT NULL, definition TEXT NOT NULL, at INTEGER NOT NULL, value REAL,
      entry REAL, entry_live INTEGER NOT NULL DEFAULT 0, overlaps TEXT, status TEXT NOT NULL, exit REAL, move REAL, hit INTEGER, base_rate REAL, base_windows INTEGER, graded_at INTEGER, note TEXT);
    CREATE INDEX IF NOT EXISTS trigger_hits_by_trigger ON trigger_hits(trigger, at);
    CREATE INDEX IF NOT EXISTS trigger_hits_pending ON trigger_hits(status, at);`);
  const sec = () => Math.floor(now() / 1000);
  const keyOf = ref => JSON.stringify(Object.keys(ref).sort().map(k => [k, ref[k]]));

  /** Record one hit under its frozen definition. A reference without price history gets its entry read now. */
  async function recordHit({ trigger, source, source_id = null, ref, direction, horizon_minutes = 60, cost_bps = 10, definition = {}, at = sec(), value = null }) {
    if (!trigger || typeof trigger !== 'string' || trigger.length > 120) throw new Error('trigger must name the rule that fired');
    if (![1, -1].includes(Math.sign(direction))) throw new Error('direction must be up (1) or down (-1)');
    if (!ref || typeof ref !== 'object') throw new Error('ref names what the hit is graded on');
    const h = Math.min(Math.max(Math.round(horizon_minutes), 5), 10080), refKey = keyOf(ref);
    const open = db.prepare("SELECT id FROM trigger_hits WHERE trigger=? AND ref_key=? AND at + horizon_minutes*60 > ? AND at <= ? AND overlaps IS NULL ORDER BY at DESC LIMIT 1").get(trigger, refKey, at, at);
    let entry = null, entryLive = 0;
    if (!ref.binance) { entry = await live(ref).catch(() => null); entryLive = 1; }
    const id = randomUUID();
    db.prepare(`INSERT INTO trigger_hits (id, trigger, source, source_id, ref, ref_key, direction, horizon_minutes, cost_bps, definition, at, value, entry, entry_live, overlaps, status)
      VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`).run(id, trigger, source, source_id, JSON.stringify(ref), refKey, Math.sign(direction), h, cost_bps, JSON.stringify(definition), at, Number.isFinite(value) ? value : null,
      Number.isFinite(entry) ? entry : null, entryLive, open?.id ?? null, open ? 'overlap' : entryLive && !Number.isFinite(entry) ? 'missed' : 'pending');
    return { id, overlaps: open?.id ?? null };
  }

  /** Grade every pending hit whose horizon has passed. */
  async function gradeDue() {
    const t = sec(), due = db.prepare("SELECT * FROM trigger_hits WHERE status='pending' AND at + horizon_minutes*60 <= ? ORDER BY at LIMIT 200").all(t);
    let graded = 0, missed = 0, waiting = 0;
    for (const r of due) {
      const ref = JSON.parse(r.ref), end = r.at + r.horizon_minutes * 60;
      let entry = r.entry, exit = null, note = null;
      try {
        if (ref.binance) { entry = await priceAt(ref, r.at); exit = await priceAt(ref, end); }
        else if (t - end <= r.horizon_minutes * 60 * toleranceShare) exit = await live(ref);
        else note = `read ${Math.round((t - end) / 60)} min after the horizon, beyond tolerance`;
      } catch (e) { note = String(e.message || e).slice(0, 160); }
      if (ref.binance && (entry === null || exit === null) && !note) { waiting++; continue; }
      const g = gradeMove({ entry, exit, direction: r.direction, cost_bps: r.cost_bps });
      if (!g) { db.prepare("UPDATE trigger_hits SET status='missed', note=?, graded_at=? WHERE id=?").run(note ?? 'no price for the entry or the horizon', t, r.id); missed++; continue; }
      const base = await history(ref, r.horizon_minutes).then(c => (c ? baseRateFrom(c, r) : null)).catch(() => null);
      db.prepare("UPDATE trigger_hits SET status='graded', entry=?, exit=?, move=?, hit=?, base_rate=?, base_windows=?, graded_at=? WHERE id=?").run(entry, exit, g.move, g.hit ? 1 : 0, base?.rate ?? null, base?.windows ?? null, t, r.id);
      graded++;
    }
    return { graded, missed, waiting };
  }

  /** Reputation per trigger (optionally one trigger or one source). */
  function reputation({ trigger, source, recent = 5 } = {}) {
    const where = [trigger ? 'trigger=?' : null, source ? 'source=?' : null].filter(Boolean), args = [trigger, source].filter(Boolean);
    const rows = db.prepare(`SELECT * FROM trigger_hits ${where.length ? `WHERE ${where.join(' AND ')}` : ''} ORDER BY at DESC`).all(...args);
    const by = new Map();
    for (const r of rows) { if (!by.has(r.trigger)) by.set(r.trigger, []); by.get(r.trigger).push(r); }
    const triggers = [...by].map(([name, hits]) => {
      const graded = hits.filter(h => h.status === 'graded'), k = graded.filter(h => h.hit).length, bases = graded.map(h => h.base_rate).filter(Number.isFinite);
      const hitRate = graded.length ? round(k / graded.length) : null, baseRate = bases.length ? round(bases.reduce((a, b) => a + b, 0) / bases.length) : null;
      return { trigger: name, definition: JSON.parse(hits[0].definition), sources: [...new Set(hits.map(h => h.source))], hits: hits.length, graded: graded.length, hit: k, hit_rate: hitRate, interval_95: wilson(k, graded.length),
        base_rate: baseRate, lift: hitRate !== null && baseRate > 0 ? round(hitRate / baseRate, 2) : null, mean_move: graded.length ? round(graded.reduce((a, h) => a + h.move, 0) / graded.length, 6) : null,
        pending: hits.filter(h => h.status === 'pending').length, overlapping: hits.filter(h => h.status === 'overlap').length, missed: hits.filter(h => h.status === 'missed').length,
        recent: hits.slice(0, recent).map(h => ({ at: h.at, ref: JSON.parse(h.ref), direction: h.direction, status: h.status, move: h.move, hit: h.hit === null ? null : !!h.hit })) };
    }).sort((a, b) => b.graded - a.graded || b.hits - a.hits);
    return { kind: 'trigger_reputation', triggers, observed_at: sec(),
      note: 'Each hit is graded once its horizon has passed, on prices published after it, under the definition frozen when it fired. Overlapping hits are kept but not counted; a missed hit could not be priced on time. The base rate is how often the same move cleared the cost over the reference\'s recent history; a hit rate means little until its interval clears it.' };
  }
  const lookup = name => reputation({ trigger: name, recent: 0 }).triggers[0] ?? null;
  const tools = () => [{ name: 'trigger_reputation', description: 'Show the forward record of each trigger that has fired (watch alerts and flow-screener crossings): graded hits, hit rate with a 95% interval against the base rate, mean move, pending and missed hits, under the definition frozen when each fired. Use to judge whether an alert or a screener signal deserves attention.',
    inputSchema: { type: 'object', properties: { trigger: { type: 'string', maxLength: 120 }, source: { type: 'string', enum: ['watch', 'screener'] } }, additionalProperties: false }, annotations: { readOnlyHint: true }, handler: reputation }];
  return { recordHit, gradeDue, reputation, lookup, tools, close: () => db.close() };
}
