// The experiment order checker (series/check-order.mjs) on databases with known answers: one built through freeze,
// grade and a signed adoption must pass; copies a writer changed around the rules (by dropping the trigger first, as
// anyone holding the database could) must fail at the row that breaks the order. Keys are made here with ssh-keygen.
import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readlinkSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { transform } from '../series/finder.mjs';
import { adoptSpec } from '../series/adopt-spec.mjs';
import { checkOrder, unpinned } from '../series/check-order.mjs';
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

test('a home that code from before the order last opened fails the rules in one line saying they were never installed', () => {
  const db = new DatabaseSync(':memory:');
  db.exec('CREATE TABLE hypotheses (id TEXT PRIMARY KEY, statement TEXT, spec TEXT, frozen_at INTEGER, data_end INTEGER, in_sample TEXT)');
  const r = checkOrder(db);
  db.close();
  assert.equal(r.rules.length, 1, r.rules.join('\n'));
  assert.match(r.rules[0], /^the order's rules were never installed here: none of its \d+ triggers and no grades or adoptions table/);
  assert.deepEqual(r.hypotheses, []);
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


// Step 3 (2026-11-22): the pinned key and the installed checker. The owner installs them root-owned with
// scripts/install-order-checker.sh; these tests run without root, so they see the "not pinned" side of every check
// and the root side only on files the system already owns.
const CLI = new URL('../series/check-order.mjs', import.meta.url).pathname;
const INSTALL = new URL('../scripts/install-order-checker.sh', import.meta.url).pathname;
const REPO = execFileSync('git', ['-C', new URL('.', import.meta.url).pathname, 'rev-parse', '--show-toplevel'], { encoding: 'utf8' }).trim();

test('a file is pinned only when root owns it and every folder above it, unwritable by group or others', t => {
  const dir = mkdtempSync(join(tmpdir(), 'pin-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  writeFileSync(join(dir, 'allowed_signers'), 'x\n');
  assert.ok(unpinned(join(dir, 'allowed_signers')).some(p => /allowed_signers is owned by uid \d+, not root/.test(p)));
  assert.deepEqual(unpinned(join(dir, 'missing')), [`${join(dir, 'missing')} does not exist`]);
  if (existsSync('/usr/bin/ssh-keygen') && process.getuid() !== 0) assert.deepEqual(unpinned('/usr/bin/ssh-keygen'), []);
});

test('with --require-pinned a checker the user can change is NOT PINNED, exit 4, and a failure still exits 1', async t => {
  const h = await home(t), file = join(h.dir, 'series.sqlite');
  const run = () => spawnSync(process.execPath, [CLI, file, '--allowed-signers', h.allowed, '--require-pinned'], { encoding: 'utf8' });
  const good = run();
  assert.equal(good.status, 4, good.stdout + good.stderr);
  assert.match(good.stdout, /NOT PINNED  checker .*\n {6}.* not root/);
  assert.match(good.stdout, /NOT PINNED  allowed_signers /);
  assert.match(good.stdout, new RegExp(`PASS {6}${h.frozen.id}`));
  h.drop('grades_after_freeze');
  assert.equal(run().status, 1);
});

test('a fake ssh-keygen earlier on PATH cannot vouch for a signature', async t => {
  const h = await home(t, { adopt: false }), other = key(h.dir, 'other'), bin = join(h.dir, 'bin');
  adoptSpec(h.db, h.frozen.id, sign(h.dir, other, h.frozen.id), () => h.state.clock);
  mkdirSync(bin);
  writeFileSync(join(bin, 'ssh-keygen'), '#!/bin/sh\nexit 0\n');
  chmodSync(join(bin, 'ssh-keygen'), 0o755);
  const run = spawnSync(process.execPath, [CLI, join(h.dir, 'series.sqlite'), '--allowed-signers', h.allowed], { encoding: 'utf8', env: { ...process.env, PATH: `${bin}:${process.env.PATH}` } });
  assert.equal(run.status, 1, run.stdout);
  assert.match(run.stdout, /does not verify for owner/);
});

/** A hardware-key public line (sk-ssh-ed25519): the type, a 32-byte point and the application, as OpenSSH writes it. */
function skKey(fill) {
  const str = b => { const n = Buffer.alloc(4); n.writeUInt32BE(b.length); return Buffer.concat([n, b]); };
  const blob = Buffer.concat([str(Buffer.from('sk-ssh-ed25519@openssh.com')), str(Buffer.alloc(32, fill)), str(Buffer.from('ssh:'))]);
  return { type: 'sk-ssh-ed25519@openssh.com', b64: blob.toString('base64'), line: `sk-ssh-ed25519@openssh.com ${blob.toString('base64')} fixture` };
}
/** The commit to install: the working tree's tracked files as a commit (git stash create stores nothing), else HEAD. */
const commit = () => execFileSync('git', ['-C', REPO, 'stash', 'create'], { encoding: 'utf8' }).trim() || execFileSync('git', ['-C', REPO, 'rev-parse', 'HEAD'], { encoding: 'utf8' }).trim();
const install = (...args) => spawnSync('bash', [INSTALL, ...args], { encoding: 'utf8' });

test('the install refuses a signing key kept in a file, and the default place without root', t => {
  const dir = mkdtempSync(join(tmpdir(), 'install-')), fileKey = key(dir, 'owner');
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const refused = install('HEAD', `${fileKey.file}.pub`, '--prefix', join(dir, 'p'), '--node', process.execPath);
  assert.equal(refused.status, 1);
  assert.match(refused.stderr, /is a ssh-ed25519 key, kept in a file: any program running as you could sign with it/);
  assert.equal(existsSync(join(dir, 'p', 'allowed_signers')), false);
  writeFileSync(join(dir, 'sk.pub'), `${skKey(7).line}\n`);
  if (process.getuid() !== 0) assert.match(install('HEAD', join(dir, 'sk.pub')).stderr, /run it with sudo/);
});

test('an install copies the reviewed commit and pins the key; without root its files are NOT PINNED, and nothing is overwritten', async t => {
  const h = await home(t, { adopt: false }), prefix = join(h.dir, 'prefix'), sha = commit(), sk = skKey(7);
  writeFileSync(join(h.dir, 'sk.pub'), `${sk.line}\n`);
  const first = install(sha, join(h.dir, 'sk.pub'), '--prefix', prefix, '--node', process.execPath);
  assert.equal(first.status, 0, first.stderr);
  assert.match(first.stdout, /not root: these files are yours/);
  assert.equal(readFileSync(join(prefix, 'allowed_signers'), 'utf8'), `owner namespaces="hsm-research-adopt" ${sk.type} ${sk.b64}\n`);
  assert.equal(readlinkSync(join(prefix, 'current')), `releases/${sha}`);
  assert.equal(readFileSync(join(prefix, 'releases', sha, 'web/research/series/check-order.mjs'), 'utf8'), execFileSync('git', ['-C', REPO, 'show', `${sha}:web/research/series/check-order.mjs`], { encoding: 'utf8' }));
  const checked = spawnSync(join(prefix, 'check-order'), [join(h.dir, 'series.sqlite')], { encoding: 'utf8' });
  assert.equal(checked.status, 4, checked.stdout + checked.stderr);
  assert.match(checked.stdout, new RegExp(`allowed_signers ${join(realpathSync(prefix), 'allowed_signers')} sha256`));
  assert.match(checked.stdout, /NOT PINNED  checker .*releases/);
  assert.match(checked.stdout, new RegExp(`PASS {6}${h.frozen.id}`));
  assert.match(install(sha, join(h.dir, 'sk.pub'), '--prefix', prefix, '--node', process.execPath).stderr, /is already installed; remove it by hand/);
  writeFileSync(join(h.dir, 'other.pub'), `${skKey(9).line}\n`);
  assert.match(install(sha, join(h.dir, 'other.pub'), '--prefix', prefix, '--node', process.execPath).stderr, /pins another key/);
  assert.equal(readFileSync(join(prefix, 'allowed_signers'), 'utf8'), `owner namespaces="hsm-research-adopt" ${sk.type} ${sk.b64}\n`);
});

// One-step adoption (2026-11-22): `adopt-spec.mjs <id> --adopt` checks the candidate, signs its hash with the owner's
// key (Touch ID with the Secure Enclave key; a file key here) and verifies the signature against the pinned key before
// it stores anything, since adoptions are append-only.
const ADOPT = new URL('../series/adopt-spec.mjs', import.meta.url).pathname;
const adopt = (h, ...flags) => spawnSync(process.execPath, [ADOPT, h.frozen.id, '--adopt', '--home', h.dir, ...flags, '--allowed-signers', h.allowed], { encoding: 'utf8' });
const adoptions = h => h.db.prepare('SELECT COUNT(*) AS n FROM adoptions').get().n;

test('one command signs a graded candidate with the owner key and adopts it, and the checker passes the adoption', async t => {
  const h = await home(t, { adopt: false });
  const run = adopt(h, '--key', h.owner.file, '--provider', 'none');
  assert.equal(run.status, 0, run.stderr);
  assert.match(run.stdout, new RegExp(`^Adopted ${h.frozen.id}`));
  assert.equal(h.row().status, 'adopted');
  const v = h.verdict();
  assert.deepEqual([v.verdict, v.reasons], ['PASS', []]);
});

test('a signature by another key, made here or brought with --signature, is refused and nothing is stored', async t => {
  const h = await home(t, { adopt: false }), other = key(h.dir, 'other');
  const signed = adopt(h, '--key', other.file, '--provider', 'none');
  assert.equal(signed.status, 1, signed.stdout);
  assert.match(signed.stderr, /does not verify against .* nothing was stored/);
  writeFileSync(join(h.dir, 'other.sig'), sign(h.dir, other, h.frozen.id));
  const brought = adopt(h, '--signature', join(h.dir, 'other.sig'));
  assert.equal(brought.status, 1, brought.stdout);
  assert.match(brought.stderr, /does not verify against/);
  assert.deepEqual([adoptions(h), h.row().status], [0, 'graded']);
});

test('a candidate that cannot be adopted is refused before anything asks for Touch ID', async t => {
  const h = await home(t, { adopt: false, grade: false });
  const run = adopt(h, '--key', join(h.dir, 'no-such-key'), '--provider', 'none');
  assert.equal(run.status, 1, run.stdout);
  assert.match(run.stderr, /no grade other than pending/);
  assert.doesNotMatch(run.stderr, /Touch ID|Signing/);
});

test('with no pinned key to verify against, nothing is signed or stored', async t => {
  const h = await home(t, { adopt: false });
  const run = adopt(h, '--allowed-signers', join(h.dir, 'missing'), '--key', h.owner.file, '--provider', 'none');
  assert.equal(run.status, 1, run.stdout);
  assert.match(run.stderr, /No pinned public key at .*missing/);
  assert.doesNotMatch(run.stderr, /Signing/);
  assert.equal(adoptions(h), 0);
});
