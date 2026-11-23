// The experiment order as database rules (2026-11-22, owner's decision): preregister, freeze, grade on bars after the
// freeze, owner adopts. The database refuses anything else, whoever writes it; series/check-order.mjs replays the rows
// for what was written before these rules or around them.
//
//   hypotheses   status moves only frozen -> graded (by a grade other than pending) -> adopted; the frozen fields never change; no row is deleted; a
//                row is inserted only for a spec preregistered at or before its freeze.
//   grades       one append-only row per grade: its first counted bar is never before the freeze's data_end. A grade
//                other than pending moves a frozen hypothesis to graded.
//   adoptions    one append-only row per adopted candidate, holding the owner's SSH signature over the spec's hash.
//                SQLite cannot verify it; the checker does. Only an adoption sets adopted_at.
import { contentHash } from './point-in-time.mjs';

/** Record one grade from the bars it counted, oldest first. The database refuses it if any is before the freeze. */
export function recordGrade(db, { id, rows, status, at }) {
  db.prepare('INSERT INTO grades (hypothesis_id, from_time, to_time, bars, content_hash, status, at) VALUES (?, ?, ?, ?, ?, ?, ?)')
    .run(id, rows[0]?.time ?? null, rows.at(-1)?.time ?? null, rows.length, rows.length ? contentHash(rows) : null, status, at);
}

/** Add the status column to a database from before these rules, and set it from what its rows already say. */
function migrate(db) {
  if (db.prepare('PRAGMA table_info(hypotheses)').all().some(c => c.name === 'status')) return;
  db.exec(`ALTER TABLE hypotheses ADD COLUMN status TEXT NOT NULL DEFAULT 'frozen';
    UPDATE hypotheses SET status = CASE WHEN adopted_at IS NOT NULL THEN 'adopted'
      WHEN json_extract(last_grade, '$.status') NOT IN ('pending') THEN 'graded' ELSE 'frozen' END;`);
}

const refuse = (name, table, when, why, event = 'UPDATE') =>
  `CREATE TRIGGER IF NOT EXISTS ${name} BEFORE ${event} ON ${table} WHEN ${when} BEGIN SELECT RAISE(ABORT, '${why}'); END;`;

/** Install the rules. Call after the hypotheses and preregistrations tables exist. */
export function orderRules(db) {
  migrate(db);
  db.exec(`CREATE TABLE IF NOT EXISTS grades (id INTEGER PRIMARY KEY, hypothesis_id TEXT NOT NULL REFERENCES hypotheses(id),
      from_time INTEGER, to_time INTEGER, bars INTEGER NOT NULL, content_hash TEXT, status TEXT NOT NULL, at INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS adoptions (hypothesis_id TEXT PRIMARY KEY REFERENCES hypotheses(id), spec_sha256 TEXT NOT NULL,
      signature TEXT NOT NULL, at INTEGER NOT NULL);
    ${refuse('hypotheses_kept', 'hypotheses', '1', 'hypotheses is append-only', 'DELETE')}
    ${refuse('hypotheses_frozen', 'hypotheses', `NEW.id IS NOT OLD.id OR NEW.statement IS NOT OLD.statement OR NEW.spec IS NOT OLD.spec
      OR NEW.frozen_at IS NOT OLD.frozen_at OR NEW.data_end IS NOT OLD.data_end OR NEW.in_sample IS NOT OLD.in_sample`,
      'a frozen hypothesis cannot change; a changed rule is a new spec, preregistered and frozen again')}
    ${refuse('hypotheses_forward', 'hypotheses', `NEW.status IS NOT OLD.status AND NOT ((OLD.status = 'frozen' AND NEW.status = 'graded'
      AND EXISTS (SELECT 1 FROM grades WHERE hypothesis_id = NEW.id AND status IS NOT 'pending'))
      OR (OLD.status = 'graded' AND NEW.status = 'adopted'))`, 'a hypothesis moves only frozen, graded (by a grade), adopted')}
    ${refuse('hypotheses_adopted_by_adoption', 'hypotheses', `(NEW.status IS NOT OLD.status OR NEW.adopted_at IS NOT OLD.adopted_at)
      AND (NEW.status = 'adopted' OR NEW.adopted_at IS NOT NULL)
      AND NOT EXISTS (SELECT 1 FROM adoptions WHERE hypothesis_id = NEW.id AND at = NEW.adopted_at)`,
      'only a signed adoption (series/adopt-spec.mjs) adopts, once; it is never changed or taken back')}
    ${refuse('hypotheses_preregistered', 'hypotheses', `NEW.status IS NOT 'frozen' OR NEW.adopted_at IS NOT NULL
      OR NOT EXISTS (SELECT 1 FROM preregistrations WHERE spec_sha256 = NEW.id AND registered_at <= NEW.frozen_at)`,
      'a hypothesis is frozen only from a spec preregistered at or before its freeze', 'INSERT')}
    ${refuse('grades_fixed', 'grades', '1', 'grades is append-only')}
    ${refuse('grades_kept', 'grades', '1', 'grades is append-only', 'DELETE')}
    ${refuse('grades_after_freeze', 'grades', `NOT EXISTS (SELECT 1 FROM hypotheses h WHERE h.id = NEW.hypothesis_id
      AND h.frozen_at <= NEW.at AND (NEW.from_time IS NULL OR NEW.from_time >= h.data_end))`,
      'a grade reads only bars after the freeze, of a hypothesis already frozen', 'INSERT')}
    CREATE TRIGGER IF NOT EXISTS grades_move AFTER INSERT ON grades WHEN NEW.status IS NOT 'pending' BEGIN
      UPDATE hypotheses SET status = 'graded' WHERE id = NEW.hypothesis_id AND status = 'frozen'; END;
    ${refuse('adoptions_fixed', 'adoptions', '1', 'adoptions is append-only')}
    ${refuse('adoptions_kept', 'adoptions', '1', 'adoptions is append-only', 'DELETE')}
    ${refuse('adoptions_signed', 'adoptions', `NEW.spec_sha256 IS NOT NEW.hypothesis_id OR NEW.signature NOT LIKE '-----BEGIN SSH SIGNATURE-----%'
      OR NOT EXISTS (SELECT 1 FROM hypotheses WHERE id = NEW.hypothesis_id AND status = 'graded' AND json_extract(spec, '$.type') = 'candidate')`,
      'an adoption needs a graded candidate and an SSH signature by the owner over its spec hash', 'INSERT')}
    CREATE TRIGGER IF NOT EXISTS adoptions_move AFTER INSERT ON adoptions BEGIN
      UPDATE hypotheses SET status = 'adopted', adopted_at = NEW.at WHERE id = NEW.hypothesis_id; END;`);
}
