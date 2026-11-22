// The experiment order as database rules (series/order-rules.mjs): preregister, freeze, grade on bars after the
// freeze, owner adopts with a signature. Each test writes one forbidden row straight into SQLite, as any writer with
// the database could, and the database refuses it. Everything runs on rows built here.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { transform } from '../series/finder.mjs';
import { adoptSpec } from '../series/adopt-spec.mjs';
import { stamp } from '../series/point-in-time.mjs';
import { createSeriesResearch } from '../series/series-research.mjs';

const DAY = 86400, START = Date.UTC(2023, 0, 2) / 1000, BAR = { rule: 'period_end', lag_seconds: 0 };
const noise = i => ((i * 7919 + 13) % 101) / 101 - 0.5;
const stamped = (values, observation) => stamp(values.map((close, i) => ({ time: START + i * DAY, close })), { publication: BAR, observation });
const RULE = [{ series: 'SIG', transform: 'zscore', window: 20, op: '>', value: 1 }];
const SIGNED = '-----BEGIN SSH SIGNATURE-----\nfixture\n-----END SSH SIGNATURE-----\n';

/** A research desk over a planted effect, with one candidate frozen at bar 700 and graded on bars 700 to 900. */
async function graded(t) {
  const home = mkdtempSync(join(tmpdir(), 'order-')), db = new DatabaseSync(join(home, 'h.sqlite'));
  t.after(() => { db.close(); rmSync(home, { recursive: true, force: true }); });
  const n = 900, signal = Array.from({ length: n }, (_, i) => 50 + 8 * Math.sin(i / 9) + 6 * noise(i * 3)), z = transform(signal, 'zscore', { window: 20, level: true }), closes = [100];
  for (let j = 0; j < n - 1; j += 1) closes.push(closes[j] * (1 + (j >= 1 && z[j - 1] > 1 ? 0.012 : 0.004 * noise(j * 5) - 0.001)));
  const state = { seen: 700, clock: (START + 700 * DAY) * 1000 };
  const data = id => ({ series_id: id, source: 'fixture', units: 'USD', as_of: 1, rows: state.seen, content_hash: 'c'.repeat(64), publication: BAR, revision: { behavior: 'final' }, point_in_time: { status: 'yes', note: '' } });
  const load = async a => (a.asset === 'SIG'
    ? { series_id: 'rate:fixture:SIG:1d', kind: 'rate', symbol: 'SIG', interval: '1d', source: 'fixture', rows: stamped(signal, 'point').slice(0, state.seen), data: data('rate:fixture:SIG:1d') }
    : { series_id: 'crypto:fixture:BTC-USD:1d', kind: 'crypto', symbol: 'BTC-USD', interval: '1d', source: 'fixture', rows: stamped(closes, 'bar').slice(0, state.seen), data: data('crypto:fixture:BTC-USD:1d') });
  const research = createSeriesResearch({ load, db, now: () => state.clock }), tool = name => research.tools().find(x => x.name === name).handler;
  const frozen = await tool('freeze_hypothesis')({ statement: 'BTC rises after the signal z-score is above one', asset: 'BTC', rule: RULE });
  const row = () => db.prepare('SELECT * FROM hypotheses WHERE id=?').get(frozen.id);
  assert.equal(row().status, 'frozen');
  assert.equal((await tool('grade_hypothesis')({ id: frozen.id })).status, 'pending');
  assert.equal(row().status, 'frozen', 'a pending grade moves nothing');
  state.seen = 900; state.clock = (START + 900 * DAY) * 1000;
  assert.equal((await tool('grade_hypothesis')({ id: frozen.id })).status, 'graded');
  assert.equal(row().status, 'graded');
  return { db, state, tool, frozen, row };
}
const refused = (db, sql, args, why) => assert.throws(() => db.prepare(sql).run(...args), why);

test('a graded candidate is adopted with a signature, and every grade it had read only bars after its freeze', async t => {
  const { db, state, frozen, row } = await graded(t);
  const grades = db.prepare('SELECT * FROM grades WHERE hypothesis_id=? ORDER BY id').all(frozen.id), h = row();
  assert.deepEqual(grades.map(g => [g.status, g.bars]), [['pending', 0], ['graded', 200]]);
  assert.ok(grades[1].from_time >= h.data_end && /^[0-9a-f]{64}$/.test(grades[1].content_hash), 'the grade names its first bar and hashes the bars it read');
  adoptSpec(db, frozen.id, SIGNED, () => state.clock);
  assert.deepEqual([row().status, row().adopted_at], ['adopted', state.clock]);
  assert.equal(db.prepare('SELECT signature FROM adoptions WHERE hypothesis_id=?').get(frozen.id).signature, SIGNED);
});

test('a grade written before the freeze is refused', async t => {
  const { db, frozen, row } = await graded(t);
  refused(db, 'INSERT INTO grades (hypothesis_id, from_time, to_time, bars, status, at) VALUES (?, ?, ?, ?, ?, ?)', [frozen.id, row().data_end, row().data_end, 1, 'graded', row().frozen_at - 1], /only bars after the freeze, of a hypothesis already frozen/);
  refused(db, 'INSERT INTO grades (hypothesis_id, from_time, to_time, bars, status, at) VALUES (?, ?, ?, ?, ?, ?)', ['no-such-spec', null, null, 0, 'pending', Date.now()], /already frozen/);
});

test('a grade reading bars from before the freeze is refused', async t => {
  const { db, frozen, row, state } = await graded(t);
  refused(db, 'INSERT INTO grades (hypothesis_id, from_time, to_time, bars, status, at) VALUES (?, ?, ?, ?, ?, ?)', [frozen.id, row().data_end - DAY, row().data_end + DAY, 2, 'graded', state.clock], /only bars after the freeze/);
});

test('an adoption without the owner signature is refused, and only an adoption adopts', async t => {
  const { db, frozen, state } = await graded(t);
  refused(db, 'INSERT INTO adoptions (hypothesis_id, spec_sha256, signature, at) VALUES (?, ?, ?, ?)', [frozen.id, frozen.id, '', state.clock], /SSH signature by the owner/);
  refused(db, 'INSERT INTO adoptions (hypothesis_id, spec_sha256, signature, at) VALUES (?, ?, ?, ?)', [frozen.id, 'f'.repeat(64), SIGNED, state.clock], /SSH signature by the owner over its spec hash/);
  refused(db, 'UPDATE hypotheses SET adopted_at=? WHERE id=?', [state.clock, frozen.id], /only a signed adoption/);
  refused(db, "UPDATE hypotheses SET status='adopted' WHERE id=?", [frozen.id], /only a signed adoption/);
});

test('a threshold changed after results come in is refused: a changed rule is a new spec', async t => {
  const { db, frozen, row } = await graded(t);
  const spec = JSON.parse(row().spec);
  spec.rule[0].value = 0.5;
  refused(db, 'UPDATE hypotheses SET spec=? WHERE id=?', [JSON.stringify(spec), frozen.id], /a frozen hypothesis cannot change/);
  for (const [column, value] of [['data_end', row().data_end + DAY], ['frozen_at', 1], ['in_sample', '{}'], ['statement', 'another claim']]) refused(db, `UPDATE hypotheses SET ${column}=? WHERE id=?`, [value, frozen.id], /cannot change/);
});

test('only a grade other than pending makes a hypothesis graded', async t => {
  const { db, row } = await graded(t);
  db.prepare('INSERT INTO preregistrations (spec_sha256, spec, registered_at) VALUES (?, ?, ?)').run('b'.repeat(64), row().spec, row().frozen_at);
  db.prepare('INSERT INTO hypotheses (id, statement, spec, frozen_at, data_end, in_sample) VALUES (?, ?, ?, ?, ?, ?)').run('b'.repeat(64), row().statement, row().spec, row().frozen_at, row().data_end, row().in_sample);
  refused(db, "UPDATE hypotheses SET status='graded' WHERE id=?", ['b'.repeat(64)], /graded \(by a grade\)/);
});

test('status only moves forward, and no row of the order is deleted or rewritten', async t => {
  const { db, frozen, state } = await graded(t);
  refused(db, "UPDATE hypotheses SET status='frozen' WHERE id=?", [frozen.id], /moves only frozen, graded \(by a grade\), adopted/);
  adoptSpec(db, frozen.id, SIGNED, () => state.clock);
  refused(db, 'UPDATE hypotheses SET adopted_at=NULL WHERE id=?', [frozen.id], /never changed or taken back/);
  refused(db, 'UPDATE hypotheses SET adopted_at=? WHERE id=?', [state.clock + 7, frozen.id], /never changed or taken back/);
  refused(db, 'INSERT INTO adoptions (hypothesis_id, spec_sha256, signature, at) VALUES (?, ?, ?, ?)', [frozen.id, frozen.id, SIGNED, state.clock + 1], /graded candidate|UNIQUE/);
  for (const table of ['hypotheses', 'grades', 'adoptions']) refused(db, `DELETE FROM ${table}`, [], /append-only/);
  refused(db, "UPDATE grades SET status='pending'", [], /append-only/);
  refused(db, "UPDATE adoptions SET signature='x'", [], /append-only/);
});

test('a hypothesis is frozen only from a spec preregistered at or before its freeze', async t => {
  const { db, row } = await graded(t);
  const h = row();
  refused(db, 'INSERT INTO hypotheses (id, statement, spec, frozen_at, data_end, in_sample) VALUES (?, ?, ?, ?, ?, ?)', ['e'.repeat(64), h.statement, h.spec, h.frozen_at, h.data_end, h.in_sample], /preregistered at or before its freeze/);
  db.prepare('INSERT INTO preregistrations (spec_sha256, spec, registered_at) VALUES (?, ?, ?)').run('d'.repeat(64), h.spec, h.frozen_at + 5);
  refused(db, 'INSERT INTO hypotheses (id, statement, spec, frozen_at, data_end, in_sample) VALUES (?, ?, ?, ?, ?, ?)', ['d'.repeat(64), h.statement, h.spec, h.frozen_at, h.data_end, h.in_sample], /preregistered at or before its freeze/);
});

test('a home from before the rules keeps its rows, gets a status from them, and its old adoption can still be graded', t => {
  const home = mkdtempSync(join(tmpdir(), 'order-legacy-')), db = new DatabaseSync(join(home, 'h.sqlite'));
  t.after(() => { db.close(); rmSync(home, { recursive: true, force: true }); });
  db.exec(`CREATE TABLE hypotheses (id TEXT PRIMARY KEY, statement TEXT NOT NULL, spec TEXT NOT NULL, frozen_at INTEGER NOT NULL, data_end INTEGER NOT NULL, in_sample TEXT NOT NULL, last_grade TEXT, graded_at INTEGER, adopted_at INTEGER)`);
  const put = db.prepare('INSERT INTO hypotheses (id, statement, spec, frozen_at, data_end, in_sample, last_grade, adopted_at) VALUES (?, ?, ?, 1, 1, ?, ?, ?)');
  put.run('a', 'adopted', '{"type":"candidate"}', '{}', '{"status":"graded"}', 5);
  put.run('g', 'graded', '{"type":"candidate"}', '{}', '{"status":"graded"}', null);
  put.run('p', 'pending', '{"type":"candidate"}', '{}', '{"status":"pending"}', null);
  put.run('f', 'never graded', '{"type":"hit_rate"}', '{}', null, null);
  createSeriesResearch({ load: async () => { throw new Error('not read'); }, db });
  assert.deepEqual(db.prepare('SELECT id, status FROM hypotheses ORDER BY id').all().map(r => [r.id, r.status]), [['a', 'adopted'], ['f', 'frozen'], ['g', 'graded'], ['p', 'frozen']]);
  db.prepare("UPDATE hypotheses SET last_grade='{\"status\":\"graded\"}', graded_at=9 WHERE id='a'").run();
  refused(db, "UPDATE hypotheses SET spec='{}' WHERE id='a'", [], /cannot change/);
});
