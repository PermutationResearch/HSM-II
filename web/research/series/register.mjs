// The register (2026-11-19): what a backtest needs written down before and around it so its numbers can be trusted
// later. Four small things, all in the series database in the research home, none of which a tool can take back:
//
//   preregistrations   a rule spec and its SHA-256, stored before any of its data is read. The hash names the spec; it
//                      is not a signature and adopts nothing (the owner adopts with series/adopt-spec.mjs).
//   trial_ledger       every rule judged on a traded series, summed for the deflated Sharpe. A repeat of the same rule
//                      or search adds nothing, so two identical runs still give the same bytes; a count never goes down.
//   viewed_windows     every range of a series the desk has read. A window read before a spec was frozen is
//                      CONTAMINATED: only bars after the freeze are a clean test.
//   pins               (kept in the frozen spec) the range, row count and content hash of each series a spec was frozen
//                      on. Grading reads those bars again and refuses when they are not the same bars.
//
// Only reads through the series desk are recorded as views; a chart seen elsewhere leaves no trace here.
import { canonicalJson, sha256 } from '../core/evidence-snapshot.mjs';
import { contentHash } from './point-in-time.mjs';

/** How a position is filled. Part of every hashed spec, so a later fill rule gives its specs other hashes. */
export const FILL = 'next_close';
export const VIEW_LABELS = Object.freeze({ viewed: 'CONTAMINATED', unviewed: 'no recorded view' });

/** SHA-256 of a spec in canonical form: the same fields give the same hash whatever their order. */
export const specHash = spec => sha256(canonicalJson(JSON.parse(JSON.stringify(spec))));

/** What a loaded series is pinned by: its range, how many rows and the hash of exactly those rows. */
export const pinOf = s => ({ series_id: s.series_id, from: s.rows[0].time, to: s.rows.at(-1).time, rows: s.rows.length, content_hash: contentHash(s.rows) });

const day = t => new Date(t * 1000).toISOString().slice(0, 10);
/** Throws unless every pinned series, read again, still holds the pinned bars. `loaded` are series as `load` returns them. */
export function checkPins(pins, loaded) {
  for (const pin of pins) {
    const series = loaded.find(s => s.series_id === pin.series_id);
    if (!series) throw new Error(`${pin.series_id} was not read again, so the bars this spec was frozen on cannot be checked`);
    const rows = series.rows.filter(r => r.time >= pin.from && r.time <= pin.to);
    if (rows.length !== pin.rows) throw new Error(`${pin.series_id}: ${rows.length} of the ${pin.rows} bars this spec was frozen on (${day(pin.from)} to ${day(pin.to)}) can be read back. Not graded: the data is not the data it was frozen on. A stored series (backfill_series) keeps its history.`);
    if (contentHash(rows) !== pin.content_hash) throw new Error(`${pin.series_id}: the bars from ${day(pin.from)} to ${day(pin.to)} differ from the bars this spec was frozen on (content hash ${pin.content_hash.slice(0, 12)}…). Not graded: the source changed its history.`);
  }
}
/** Days of history a read needs so that every pinned bar is in it. */
export const daysFor = (pins, base, nowMs) => Math.max(base, ...pins.map(p => Math.ceil((nowMs / 1000 - p.from) / 86400) + 2));

const APPEND_ONLY = (table, extra = '') => `CREATE TRIGGER IF NOT EXISTS ${table}_kept BEFORE DELETE ON ${table} BEGIN SELECT RAISE(ABORT, '${table} is append-only'); END;${extra}`;

/** The ranges of each series the desk has read. `record` is called by the series desk on every read. */
export function createViews({ db, now = () => Date.now() }) {
  // A read now writes one row, so a second process holding the database for a moment must not fail the read: wait
  // for it (2 s) where no wait was set. A view that still cannot be written fails the read; it is never dropped.
  if (!db.prepare('PRAGMA busy_timeout').get().timeout) db.exec('PRAGMA busy_timeout=2000');
  db.exec(`CREATE TABLE IF NOT EXISTS viewed_windows (id INTEGER PRIMARY KEY, series_id TEXT NOT NULL, from_time INTEGER NOT NULL, to_time INTEGER NOT NULL, at INTEGER NOT NULL, UNIQUE (series_id, from_time, to_time));
    ${APPEND_ONLY('viewed_windows', `CREATE TRIGGER IF NOT EXISTS viewed_windows_fixed BEFORE UPDATE ON viewed_windows BEGIN SELECT RAISE(ABORT, 'viewed_windows is append-only'); END;`)}`);
  const insert = db.prepare('INSERT OR IGNORE INTO viewed_windows (series_id, from_time, to_time, at) VALUES (?, ?, ?, ?)');
  return {
    /** One read of a series: the range of the rows that were returned. */
    record: (series_id, rows) => { if (series_id && rows?.length) insert.run(String(series_id), rows[0].time, rows.at(-1).time, now()); },
    /** A point in the record: views up to here were made before whatever happens next. */
    mark: () => db.prepare('SELECT COALESCE(MAX(id), 0) n FROM viewed_windows').get().n,
    /** Was any part of `from`..`to` of this series read at or before `mark`? */
    before: (series_id, from, to, mark) => !!db.prepare('SELECT 1 FROM viewed_windows WHERE series_id=? AND id<=? AND from_time<=? AND to_time>=? LIMIT 1').get(String(series_id), mark, to, from),
  };
}

export function createRegister({ db, now = () => Date.now() }) {
  db.exec(`CREATE TABLE IF NOT EXISTS preregistrations (spec_sha256 TEXT PRIMARY KEY, spec TEXT NOT NULL, registered_at INTEGER NOT NULL);
    ${APPEND_ONLY('preregistrations', `CREATE TRIGGER IF NOT EXISTS preregistrations_fixed BEFORE UPDATE ON preregistrations BEGIN SELECT RAISE(ABORT, 'preregistrations is append-only'); END;`)}
    CREATE TABLE IF NOT EXISTS trial_ledger (id INTEGER PRIMARY KEY, series_id TEXT NOT NULL, ref TEXT NOT NULL, tool TEXT NOT NULL, trials INTEGER NOT NULL CHECK (trials > 0), at INTEGER NOT NULL, UNIQUE (series_id, ref));
    ${APPEND_ONLY('trial_ledger', `CREATE TRIGGER IF NOT EXISTS trial_ledger_never_lower BEFORE UPDATE ON trial_ledger WHEN NEW.trials < OLD.trials OR NEW.series_id IS NOT OLD.series_id OR NEW.ref IS NOT OLD.ref BEGIN SELECT RAISE(ABORT, 'a trial count never goes down'); END;`)}`);
  const views = createViews({ db, now });
  const addTrials = db.prepare('INSERT INTO trial_ledger (series_id, ref, tool, trials, at) VALUES (?, ?, ?, ?, ?) ON CONFLICT (series_id, ref) DO UPDATE SET trials = MAX(trials, excluded.trials)');
  const trialsFor = series_id => db.prepare('SELECT COALESCE(SUM(trials), 0) n FROM trial_ledger WHERE series_id=?').get(String(series_id)).n;
  return {
    views,
    /** Store a spec under its hash, before its data is read. The same spec again keeps its first time. */
    register(spec) {
      const spec_sha256 = specHash(spec);
      db.prepare('INSERT OR IGNORE INTO preregistrations (spec_sha256, spec, registered_at) VALUES (?, ?, ?)').run(spec_sha256, canonicalJson(JSON.parse(JSON.stringify(spec))), now());
      return { spec_sha256, registered_at: db.prepare('SELECT registered_at FROM preregistrations WHERE spec_sha256=?').get(spec_sha256).registered_at };
    },
    /**
     * Count rules judged on a traded series and return every rule judged on it so far. `what` says which rules they
     * were (the rule, or the search's settings): the same `what` again is the same trials, not new ones.
     */
    countTrials({ series_id, tool, trials, what }) {
      if (!Number.isInteger(trials) || trials < 1) throw new Error('trials must be a whole number of rules, at least 1');
      addTrials.run(String(series_id), specHash({ tool, what }), String(tool), trials, now());
      return trialsFor(series_id);
    },
    trialsFor,
  };
}
