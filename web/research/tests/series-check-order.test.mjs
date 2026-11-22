// The experiment order checker (series/check-order.mjs) on databases with known answers: one built through freeze,
// grade and a signed adoption must pass; copies a writer changed around the rules (by dropping the trigger first, as
// anyone holding the database could) must fail at the row that breaks the order. Keys are made here with ssh-keygen.
import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { transform } from '../series/finder.mjs';
import { adoptSpec } from '../series/adopt-spec.mjs';
import { checkOrder } from '../series/check-order.mjs';
import { stamp } from '../series/point-in-time.mjs';
import { specHash } from '../series/register.mjs';
import { createSeriesResearch } from '../series/series-research.mjs';

const DAY = 86400, START = Date.UTC(2023, 0, 2) / 1000, BAR = { rule: 'period_end', lag_seconds: 0 };
const noise = i => ((i * 7919 + 13) % 101) / 101 - 0.5;
const stamped = (values, observation) => stamp(values.map((close, i) => ({ time: START + i * DAY, close })), { publication: BAR, observation });
const RULE = [{ series: 'SIG', transform: 'zscore', window: 20, op: '>', value: 1 }], BTC = 'crypto:fixture:BTC-USD:1d';

/** An SSH key and the allowed_signers file that pins it for `owner` in the adoption namespace. */
function key(dir, name) {
  execFileSync('ssh-keygen', ['-q', '-t', 'ed25519', '-N', '', '-C', name, '-f', join(dir, name)]);
  return { file: join(dir, name), pub: readFileSync(`${join(dir, name)}.pub`, 'utf8').trim() };
}
function sign(dir, k, message) {
  writeFileSync(join(dir, 'msg'), message);
  rmSync(join(dir, 'msg.sig'), { force: true });
  execFileSync('ssh-keygen', ['-q', '-Y', 'sign', '-n', 'hsm-research-adopt', '-f', k.file, join(dir, 'msg')], { stdio: 'ignore' });
  return readFileSync(join(dir, 'msg.sig'), 'utf8');
}

/** A database with one candidate frozen at bar 700, graded on bars 700 to 900, and (unless `adopt` is false) adopted. */
async function home(t, { adopt = true, grade = true } = {}) {
  const dir = mkdtempSync(join(tmpdir(), 'check-order-')), db = new DatabaseSync(join(dir, 'series.sqlite'));
  t.after(() => { db.close(); rmSync(dir, { recursive: true, force: true }); });
  const owner = key(dir, 'owner'), allowed = join(dir, 'allowed_signers');
  writeFileSync(allowed, `owner namespaces="hsm-research-adopt" ${owner.pub}\n`);
  const n = 900, signal = Array.from({ length: n }, (_, i) => 50 + 8 * Math.sin(i / 9) + 6 * noise(i * 3)), z = transform(signal, 'zscore', { window: 20, level: true }), closes = [100];
  for (let j = 0; j < n - 1; j += 1) closes.push(closes[j] * (1 + (j >= 1 && z[j - 1] > 1 ? 0.012 : 0.004 * noise(j * 5) - 0.001)));
  const state = { seen: 700, clock: (START + 700 * DAY) * 1000 };
  const data = id => ({ series_id: id, source: 'fixture', units: 'USD', as_of: 1, rows: state.seen, content_hash: 'c'.repeat(64), publication: BAR, revision: { behavior: 'final' }, point_in_time: { status: 'yes', note: '' } });
  const load = async a => (a.asset === 'SIG'
    ? { series_id: 'rate:fixture:SIG:1d', kind: 'rate', symbol: 'SIG', interval: '1d', source: 'fixture', rows: stamped(signal, 'point').slice(0, state.seen), data: data('rate:fixture:SIG:1d') }
    : { series_id: BTC, kind: 'crypto', symbol: 'BTC-USD', interval: '1d', source: 'fixture', rows: stamped(closes, 'bar').slice(0, state.seen), data: data(BTC) });
  const research = createSeriesResearch({ load, db, now: () => state.clock }), tool = name => research.tools().find(x => x.name === name).handler;
  const frozen = await tool('freeze_hypothesis')({ statement: 'BTC rises after the signal z-score is above one', asset: 'BTC', rule: RULE });
  state.seen = 900; state.clock = (START + 900 * DAY) * 1000;
  if (grade) assert.equal((await tool('grade_hypothesis')({ id: frozen.id })).status, 'graded');
  if (adopt && grade) adoptSpec(db, frozen.id, sign(dir, owner, frozen.id), () => state.clock);
  const row = () => db.prepare('SELECT * FROM hypotheses WHERE id=?').get(frozen.id);
  const check = (options = { allowedSigners: allowed }) => checkOrder(db, options);
  const verdict = (options) => { const r = check(options); return { rules: r.rules, ...r.hypotheses.find(h => h.id === frozen.id) }; };
  return { dir, db, state, frozen, row, owner, allowed, check, verdict, tool, drop: name => db.exec(`DROP TRIGGER ${name}`) };
}
const failsWith = (v, why) => { assert.equal(v.verdict, 'FAIL', v.reasons.join('; ')); assert.ok(v.reasons.some(r => why.test(r)), `no reason matches ${why}: ${v.reasons.join('; ')}`); };

test('a database built through freeze, grade and a signed adoption passes, and without the pinned key it is unverified', async t => {
  const h = await home(t);
  const v = h.verdict();
  assert.deepEqual([v.rules, v.verdict, v.reasons], [[], 'PASS', []]);
  const u = h.verdict({});
  assert.deepEqual([u.verdict, u.reasons], ['UNVERIFIED', ['adoption signature not verified: no --allowed-signers']]);
});

test('the command prints its hashes and exits 0 on a good database, 1 on a broken one', async t => {
  const h = await home(t), file = join(h.dir, 'series.sqlite'), cli = new URL('../series/check-order.mjs', import.meta.url).pathname;
  const run = () => spawnSync(process.execPath, [cli, file, '--allowed-signers', h.allowed], { encoding: 'utf8' });
  const good = run();
  assert.equal(good.status, 0, good.stdout + good.stderr);
  assert.match(good.stdout, /^check-order\.mjs sha256 [0-9a-f]{64}\ndatabase .* sha256 [0-9a-f]{64}\nallowed_signers .* sha256 [0-9a-f]{64}\nPASS  rules/);
  h.drop('grades_after_freeze');
  const broken = run();
  assert.equal(broken.status, 1);
  assert.match(broken.stdout, /FAIL  rules\n {6}trigger grades_after_freeze is missing/);
});

test('a grade written before the freeze fails', async t => {
  const h = await home(t, { adopt: false });
  h.drop('grades_after_freeze');
  h.db.prepare('INSERT INTO grades (hypothesis_id, from_time, to_time, bars, status, at) VALUES (?, ?, ?, ?, ?, ?)').run(h.frozen.id, h.row().data_end + DAY, h.row().data_end + DAY, 1, 'graded', h.row().frozen_at - 1);
  failsWith(h.verdict(), /grade row \d+ was written at .* before the freeze/);
});

test('a grade reading bars from before the freeze fails', async t => {
  const h = await home(t, { adopt: false });
  h.drop('grades_after_freeze');
  h.db.prepare('INSERT INTO grades (hypothesis_id, from_time, to_time, bars, status, at) VALUES (?, ?, ?, ?, ?, ?)').run(h.frozen.id, h.row().data_end - DAY, h.row().data_end + DAY, 2, 'graded', h.state.clock);
  failsWith(h.verdict(), /grade row \d+ read bars from .* before data_end/);
});

test('an adoption with no signature fails', async t => {
  const h = await home(t, { adopt: false });
  h.drop('hypotheses_adopted_by_adoption');
  h.db.prepare("UPDATE hypotheses SET status='adopted', adopted_at=? WHERE id=?").run(h.state.clock, h.frozen.id);
  failsWith(h.verdict(), /adopted with no adoption row: no signature/);
});

test('an adoption with a garbage signature fails', async t => {
  const h = await home(t, { adopt: false });
  h.drop('adoptions_signed');
  h.db.prepare('INSERT INTO adoptions (hypothesis_id, spec_sha256, signature, at) VALUES (?, ?, ?, ?)').run(h.frozen.id, h.frozen.id, 'garbage', h.state.clock);
  failsWith(h.verdict(), /holds no SSH signature/);
});

test('an adoption signed by another key fails, though the database cannot tell', async t => {
  const h = await home(t, { adopt: false }), other = key(h.dir, 'other');
  adoptSpec(h.db, h.frozen.id, sign(h.dir, other, h.frozen.id), () => h.state.clock);
  failsWith(h.verdict(), /does not verify for owner/);
});

test('an adoption signed over another hash fails', async t => {
  const h = await home(t, { adopt: false });
  adoptSpec(h.db, h.frozen.id, sign(h.dir, h.owner, 'f'.repeat(64)), () => h.state.clock);
  failsWith(h.verdict(), /does not verify for owner over this spec hash/);
});

test('a threshold changed after a grade fails: the frozen rule is not the preregistered one', async t => {
  const h = await home(t);
  h.drop('hypotheses_frozen');
  const spec = JSON.parse(h.row().spec);
  spec.rule[0].value = 0.5;
  h.db.prepare('UPDATE hypotheses SET spec=? WHERE id=?').run(JSON.stringify(spec), h.frozen.id);
  failsWith(h.verdict(), /frozen rule differs from the preregistered spec/);
});

test('a spec frozen with no earlier preregistration fails', async t => {
  const h = await home(t, { adopt: false });
  h.drop('hypotheses_preregistered');
  const old = h.row(), registered = { ...JSON.parse(h.db.prepare('SELECT spec FROM preregistrations WHERE spec_sha256=?').get(old.id).spec), statement: 'BTC rises after the signal z-score is above one, again' }, id = specHash(registered);
  h.db.prepare('INSERT INTO preregistrations (spec_sha256, spec, registered_at) VALUES (?, ?, ?)').run(id, JSON.stringify(registered), old.frozen_at + 1000);
  h.db.prepare('INSERT INTO hypotheses (id, statement, spec, frozen_at, data_end, in_sample) VALUES (?, ?, ?, ?, ?, ?)').run(id, registered.statement, old.spec, old.frozen_at, old.data_end, old.in_sample);
  const late = h.check().hypotheses.find(x => x.id === id);
  failsWith(late, /preregistered at \d+, after its freeze/);
  const missing = 'a'.repeat(64);
  h.db.prepare('INSERT INTO hypotheses (id, statement, spec, frozen_at, data_end, in_sample) VALUES (?, ?, ?, ?, ?, ?)').run(missing, old.statement, old.spec, old.frozen_at, old.data_end, old.in_sample);
  failsWith(h.check().hypotheses.find(x => x.id === missing), /no preregistration row has its hash/);
});

test('a window labelled clean that was viewed before registration fails', async t => {
  const h = await home(t);
  const spec = JSON.parse(h.row().spec), registered_at = h.db.prepare('SELECT registered_at FROM preregistrations WHERE spec_sha256=?').get(h.frozen.id).registered_at;
  assert.equal(spec.windows_viewed.holdout, 'no recorded view');
  const from = Date.parse(spec.windows.test_from) / 1000;
  h.db.prepare('INSERT INTO viewed_windows (series_id, from_time, to_time, at) VALUES (?, ?, ?, ?)').run(BTC, from, from + 10 * DAY, registered_at - 1);
  failsWith(h.verdict(), /the holdout window is labelled "no recorded view", but viewed_windows row \d+ read crypto:fixture:BTC-USD:1d over it before registration/);
});

test('a dropped or changed trigger fails the rules', async t => {
  const h = await home(t);
  h.drop('adoptions_fixed');
  h.db.exec("DROP TRIGGER grades_kept; CREATE TRIGGER grades_kept BEFORE DELETE ON grades WHEN 0 BEGIN SELECT 1; END;");
  const { rules } = h.check();
  assert.ok(rules.some(r => /trigger adoptions_fixed is missing/.test(r)) && rules.some(r => /trigger grades_kept differs/.test(r)), rules.join('; '));
});

test('a hypothesis frozen before the register is listed as legacy, not failed', async t => {
  const h = await home(t, { adopt: false });
  h.drop('hypotheses_preregistered');
  const old = h.row(), { registered_at: _r, pins: _p, ...legacy } = JSON.parse(old.spec);
  h.db.prepare('INSERT INTO hypotheses (id, statement, spec, frozen_at, data_end, in_sample) VALUES (?, ?, ?, ?, ?, ?)').run('11111111-2222-4333-8444-555555555555', old.statement, JSON.stringify(legacy), old.frozen_at, old.data_end, old.in_sample);
  const v = h.check().hypotheses.find(x => x.id === '11111111-2222-4333-8444-555555555555');
  assert.deepEqual([v.verdict, v.reasons], ['LEGACY', ['frozen before the register: no preregistration to check']]);
});

test('a preregistration changed after the fact fails: it no longer hashes to its key', async t => {
  const h = await home(t, { adopt: false });
  h.drop('preregistrations_fixed');
  const p = JSON.parse(h.db.prepare('SELECT spec FROM preregistrations WHERE spec_sha256=?').get(h.frozen.id).spec);
  p.rule[0].value = 0.5;
  h.db.prepare('UPDATE preregistrations SET spec=? WHERE spec_sha256=?').run(JSON.stringify(p), h.frozen.id);
  failsWith(h.verdict(), /does not hash to its own key: the registered spec was changed/);
});

test('a statement changed after the freeze fails', async t => {
  const h = await home(t, { adopt: false });
  h.drop('hypotheses_frozen');
  h.db.prepare('UPDATE hypotheses SET statement=? WHERE id=?').run('BTC falls after the signal z-score is above one', h.frozen.id);
  failsWith(h.verdict(), /frozen statement differs from the preregistered spec/);
});

test('a hypothesis marked graded with no grade fails', async t => {
  const h = await home(t, { adopt: false, grade: false });
  h.drop('hypotheses_forward');
  h.db.prepare("UPDATE hypotheses SET status='graded' WHERE id=?").run(h.frozen.id);
  failsWith(h.verdict(), /status graded with no grade other than pending/);
});

test('an adoption row that disagrees with its hypothesis fails on each point', async t => {
  const h = await home(t, { adopt: false });
  for (const name of ['adoptions_signed', 'adoptions_move', 'hypotheses_adopted_by_adoption']) h.drop(name);
  const early = h.row().frozen_at - 1;
  h.db.prepare('INSERT INTO adoptions (hypothesis_id, spec_sha256, signature, at) VALUES (?, ?, ?, ?)').run(h.frozen.id, 'f'.repeat(64), sign(h.dir, h.owner, h.frozen.id), early);
  h.db.prepare("UPDATE hypotheses SET status='adopted', adopted_at=? WHERE id=?").run(h.state.clock, h.frozen.id);
  const v = h.verdict();
  for (const why of [/adopted_at \d+ is not the adoption's time/, /adoption row signs f{12}…, not this spec/, /adoption at \d+ is before the freeze/, /adoption at \d+ came before any grade other than pending/]) failsWith(v, why);
});

test('an adopted hit-rate hypothesis fails', async t => {
  const h = await home(t, { adopt: false });
  h.state.seen = 700; h.state.clock = (START + 700 * DAY) * 1000;
  const plain = await h.tool('freeze_hypothesis')({ statement: 'An older hit-rate hypothesis', asset: 'BTC', rule: [{ feature: 'rsi_14', op: '<=', value: 30 }] });
  for (const name of ['adoptions_signed', 'hypotheses_forward']) h.drop(name);
  h.db.prepare("UPDATE hypotheses SET status='graded' WHERE id=?").run(plain.id);
  h.db.prepare('INSERT INTO adoptions (hypothesis_id, spec_sha256, signature, at) VALUES (?, ?, ?, ?)').run(plain.id, plain.id, sign(h.dir, h.owner, plain.id), h.state.clock);
  failsWith(h.check().hypotheses.find(x => x.id === plain.id), /a hit-rate hypothesis was adopted/);
});

