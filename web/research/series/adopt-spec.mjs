#!/usr/bin/env node
// Adopting a frozen candidate spec (2026-11-18). This is the owner's act and only the owner's: it is a command run by
// hand in a terminal, never a tool, and nothing in the research chat calls it. A candidate the finder found stays a
// candidate, whatever its numbers, until its frozen spec is adopted here.
//
//   node web/research/series/adopt-spec.mjs                 lists frozen candidate specs
//   node web/research/series/adopt-spec.mjs <id>            shows one with the numbers it was frozen with
//   node web/research/series/adopt-spec.mjs <id> --adopt    marks it adopted
//   ... --home <dir>                                        a research home other than the default
import { existsSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { realpathSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
import { researchHome } from '../core/research-home.mjs';

const read = row => ({ id: row.id, statement: row.statement, frozen_at: new Date(row.frozen_at).toISOString(), adopted_at: row.adopted_at === null ? null : new Date(row.adopted_at).toISOString(), spec: JSON.parse(row.spec), in_sample: JSON.parse(row.in_sample), last_grade: row.last_grade ? JSON.parse(row.last_grade) : null });
/** The frozen candidate specs in a series database, newest first. */
export function candidateSpecs(db) { return db.prepare('SELECT * FROM hypotheses ORDER BY frozen_at DESC').all().map(read).filter(h => h.spec.type === 'candidate'); }
/** Marks one frozen candidate spec adopted. Refuses anything that is not a candidate spec, and a second adoption. */
export function adoptSpec(db, id, now = () => Date.now()) {
  const row = db.prepare('SELECT * FROM hypotheses WHERE id=?').get(String(id ?? ''));
  if (!row) throw new Error(`No frozen spec ${id}`);
  const spec = read(row);
  if (spec.spec.type !== 'candidate') throw new Error(`${id} is a hit-rate hypothesis, not a candidate spec`);
  if (spec.adopted_at) throw new Error(`${id} was already adopted on ${spec.adopted_at}`);
  db.prepare('UPDATE hypotheses SET adopted_at=? WHERE id=? AND adopted_at IS NULL').run(now(), row.id);
  return read(db.prepare('SELECT * FROM hypotheses WHERE id=?').get(row.id));
}

const isMain = (() => { try { return realpathSync(process.argv[1] ?? '') === realpathSync(fileURLToPath(import.meta.url)); } catch { return false; } })();
if (isMain) {
  const args = process.argv.slice(2), at = args.indexOf('--home'), home = at >= 0 ? resolve(args[at + 1] ?? '') : researchHome(), id = args.find((a, i) => !a.startsWith('--') && (at < 0 || i !== at + 1)), file = join(home, 'series.sqlite');
  if (!existsSync(file)) { console.error(`No series database at ${file}`); process.exit(1); }
  const db = new DatabaseSync(file);
  try {
    if (!db.prepare('PRAGMA table_info(hypotheses)').all().some(c => c.name === 'adopted_at')) throw new Error('This research home has no frozen candidate specs yet');
    if (!id) { const all = candidateSpecs(db); console.log(all.length ? all.map(h => `${h.adopted_at ? 'adopted ' : 'frozen  '} ${h.id}  ${h.spec.candidate_id}  ${h.statement}`).join('\n') : 'No frozen candidate specs.'); }
    else if (!args.includes('--adopt')) { const h = candidateSpecs(db).find(x => x.id === id); if (!h) throw new Error(`No frozen candidate spec ${id}`); console.log(JSON.stringify(h, null, 1)); console.log(`\nStill a candidate. To adopt it: node web/research/series/adopt-spec.mjs ${id} --adopt`); }
    else { const h = adoptSpec(db, id); console.log(`Adopted ${h.id} (${h.spec.candidate_id}) at ${h.adopted_at}: ${h.statement}`); }
  } catch (error) { console.error(error.message); process.exitCode = 1; } finally { db.close(); }
}
