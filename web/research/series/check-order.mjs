#!/usr/bin/env node
// The experiment order checker (2026-11-22). Read-only: it replays a research home's series database for anything
// written outside the order's rules (series/order-rules.mjs) or before them, and verifies each adoption's signature
// against the owner's pinned public key. The authoritative copy is the one the owner installs where agents cannot
// write; this one is the reviewed source. It prints its own hash so the two can be compared.
//
//   node web/research/series/check-order.mjs <series.sqlite> [--allowed-signers <file>] [--identity owner] [--require-pinned]
//
// With no --allowed-signers it uses the pinned key at /usr/local/share/hsm-research-order/allowed_signers when there
// is one. --require-pinned (what the installed `check-order` wrapper passes) also checks that nothing this run trusts
// can be changed by the user running it, which is every agent working as the owner: the checker and every module
// beside it, the allowed_signers file, node and ssh-keygen, with each folder above them, must be root-owned and not
// writable by group or others. Anything else is NOT PINNED, exit 4 if nothing failed.
//
// PASS        a hypothesis whose rows keep the order
// FAIL        a row that breaks it, named; exit 1
// LEGACY      frozen before the register, or graded before grades were recorded: listed, not failed
// UNVERIFIED  an adoption whose signature was not checked (no --allowed-signers); exit 3 if nothing failed
// NOT PINNED  with --require-pinned, a file this run trusts that the user can change; exit 4 if nothing failed
//
// An adoption with no signature fails even if it predates the rules: the rows cannot tell it from one written
// around them.
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, lstatSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { DatabaseSync } from 'node:sqlite';
import { canonicalJson } from '../core/evidence-snapshot.mjs';
import { specHash, VIEW_LABELS } from './register.mjs';
import { createSeriesResearch } from './series-research.mjs';
import { ADOPT_NAMESPACE } from './adopt-spec.mjs';

const DAY = 86400;
/** Where the owner installs the checker and the pinned key (series/../scripts/install-order-checker.sh). */
export const PINNED_DIR = '/usr/local/share/hsm-research-order';
// By absolute path: a PATH lookup would let anything earlier on PATH answer for it.
const SSH_KEYGEN = '/usr/bin/ssh-keygen';
const fileHash = path => createHash('sha256').update(readFileSync(path)).digest('hex');
const same = (a, b) => canonicalJson(a ?? null) === canonicalJson(b ?? null);
// The fields a frozen spec shares with its preregistration: a change to any of them is a new experiment.
const SHARED = { candidate: ['type', 'code_version', 'fill', 'series', 'rule', 'costs', 'split'],
  hit_rate: ['asset', 'kind', 'interval', 'source', 'series_id', 'rule', 'horizon', 'threshold_pct', 'direction', 'min_samples'] };
const WINDOWS = { train: 'train', validation: 'validation', holdout: 'test' };

/** The triggers a database made by the current code has, by name, with their SQL. */
function expectedTriggers() {
  const mem = new DatabaseSync(':memory:');
  try {
    createSeriesResearch({ load: async () => { throw new Error('not read'); }, db: mem });
    return new Map(mem.prepare("SELECT name, sql FROM sqlite_master WHERE type='trigger'").all().map(t => [t.name, t.sql]));
  } finally { mem.close(); }
}

/** Verify one SSH signature over the spec hash (no newline) in the adoption namespace. */
function verified(signature, hash, allowedSigners, identity) {
  const dir = mkdtempSync(join(tmpdir(), 'check-order-'));
  try {
    writeFileSync(join(dir, 'sig'), signature);
    const run = spawnSync(SSH_KEYGEN, ['-Y', 'verify', '-f', allowedSigners, '-I', identity, '-n', ADOPT_NAMESPACE, '-s', join(dir, 'sig')], { input: hash, encoding: 'utf8' });
    return run.status === 0;
  } finally { rmSync(dir, { recursive: true, force: true }); }
}

/** Why `path` is not pinned: [] when it, every folder above it and (with `tree`) everything under it is root-owned
 * and not writable by group or others, so a process running as an ordinary user cannot change what it holds. */
export function unpinned(path, { tree = false } = {}) {
  let real;
  try { real = realpathSync(path); } catch { return [`${path} does not exist`]; }
  const problems = [];
  const judge = p => {
    const s = lstatSync(p);
    if (s.uid !== 0) problems.push(`${p} is owned by uid ${s.uid}, not root`);
    else if (s.mode & 0o022) problems.push(`${p} is writable by group or others`);
    return s;
  };
  for (let p = dirname(real); ; p = dirname(p)) { judge(p); if (p === dirname(p)) break; }
  const walk = p => { const s = judge(p); if (tree && s.isDirectory()) for (const name of readdirSync(p)) walk(join(p, name)); };
  walk(real);
  return problems;
}

/** Every finding for one database: { rules: [...], hypotheses: [{ id, verdict, reasons }] }. */
export function checkOrder(db, { allowedSigners = null, identity = 'owner' } = {}) {
  const has = name => !!db.prepare("SELECT 1 FROM sqlite_master WHERE name=?").get(name);
  const rules = [];
  const actual = new Map(db.prepare("SELECT name, sql FROM sqlite_master WHERE type='trigger'").all().map(t => [t.name, t.sql]));
  const expected = expectedTriggers();
  if (![...expected.keys()].some(name => actual.has(name)) && !has('grades') && !has('adoptions')) {
    // A home last opened by code from before the order: nothing was dropped, nothing was ever there.
    rules.push(`the order's rules were never installed here: none of its ${expected.size} triggers and no grades or adoptions table; code from before them last opened this home, and nothing in it stops a writer`);
  } else {
    for (const [name, sql] of expected) {
      if (!actual.has(name)) rules.push(`trigger ${name} is missing: rows written without it may break the order`);
      else if (actual.get(name) !== sql) rules.push(`trigger ${name} differs from the current code's`);
    }
  }
  const prereg = has('preregistrations') ? db.prepare('SELECT * FROM preregistrations WHERE spec_sha256=?') : null;
  const grades = has('grades') ? db.prepare('SELECT * FROM grades WHERE hypothesis_id=? ORDER BY id') : null;
  const adoption = has('adoptions') ? db.prepare('SELECT * FROM adoptions WHERE hypothesis_id=?') : null;
  const views = has('viewed_windows') ? db.prepare('SELECT * FROM viewed_windows WHERE series_id=? AND at<? AND from_time<=? AND to_time>=? ORDER BY id LIMIT 1') : null;
  const columns = new Set(db.prepare('PRAGMA table_info(hypotheses)').all().map(c => c.name));
  const hypotheses = [];
  for (const h of db.prepare('SELECT * FROM hypotheses ORDER BY frozen_at, id').all()) {
    const fail = [], legacy = [], unverified = [], spec = JSON.parse(h.spec), type = spec.type === 'candidate' ? 'candidate' : 'hit_rate';
    // Preregistration: before the freeze, under its own hash, and the frozen spec still what was registered.
    const p = prereg?.get(h.id);
    if (!p) (spec.registered_at === undefined ? legacy : fail).push(spec.registered_at === undefined ? 'frozen before the register: no preregistration to check' : 'its spec says it was registered, but no preregistration row has its hash');
    else {
      const registered = JSON.parse(p.spec);
      if (specHash(registered) !== h.id) fail.push(`preregistration ${h.id.slice(0, 12)}… does not hash to its own key: the registered spec was changed`);
      if (p.registered_at > h.frozen_at) fail.push(`preregistered at ${p.registered_at}, after its freeze at ${h.frozen_at}`);
      for (const key of SHARED[type]) if (!same(spec[key], registered[key])) fail.push(`frozen ${key} differs from the preregistered spec: a changed ${key} is a new experiment`);
      if (registered.statement !== undefined && registered.statement !== h.statement) fail.push('frozen statement differs from the preregistered spec');
      // A window labelled clean had no view of a pinned series before registration (the freeze's own reads come after).
      if (type === 'candidate' && views && spec.windows && spec.windows_viewed) for (const [label, name] of Object.entries(WINDOWS)) {
        if (spec.windows_viewed[label] !== VIEW_LABELS.unviewed) continue;
        const from = Date.parse(spec.windows[`${name}_from`]) / 1000, to = Date.parse(spec.windows[`${name}_to`]) / 1000 + DAY;
        for (const pin of spec.pins ?? []) { const v = views.get(pin.series_id, p.registered_at, to, from); if (v) fail.push(`the ${label} window is labelled "${VIEW_LABELS.unviewed}", but viewed_windows row ${v.id} read ${pin.series_id} over it before registration`); }
      }
    }
    // Grades: written after the freeze, on bars after data_end.
    const rows = grades?.all(h.id) ?? [];
    for (const g of rows) {
      if (g.at < h.frozen_at) fail.push(`grade row ${g.id} was written at ${g.at}, before the freeze at ${h.frozen_at}`);
      if (g.from_time === null ? g.bars !== 0 : g.from_time < h.data_end) fail.push(`grade row ${g.id} read bars from ${g.from_time}, before data_end ${h.data_end}`);
    }
    const counted = rows.filter(g => g.status !== 'pending'), lastGrade = h.last_grade ? JSON.parse(h.last_grade).status : null;
    const status = columns.has('status') ? h.status : (h.adopted_at !== null ? 'adopted' : lastGrade && lastGrade !== 'pending' ? 'graded' : 'frozen');
    if ((status === 'graded' || status === 'adopted') && !counted.length) (rows.length || !lastGrade || lastGrade === 'pending' ? fail : legacy).push(rows.length || !lastGrade || lastGrade === 'pending' ? `status ${status} with no grade other than pending` : 'graded before grades were recorded: only last_grade says so');
    // Adoption: only a signed adoption, of a graded candidate, after its freeze and a grade.
    const a = adoption?.get(h.id);
    if (status === 'adopted' || h.adopted_at !== null || a) {
      if (!a) fail.push('adopted with no adoption row: no signature');
      else {
        if (type !== 'candidate') fail.push('a hit-rate hypothesis was adopted');
        if (a.at !== h.adopted_at) fail.push(`adopted_at ${h.adopted_at} is not the adoption's time ${a.at}`);
        if (a.spec_sha256 !== h.id) fail.push(`adoption row signs ${String(a.spec_sha256).slice(0, 12)}…, not this spec`);
        if (a.at < h.frozen_at) fail.push(`adoption at ${a.at} is before the freeze at ${h.frozen_at}`);
        if (counted.length && !counted.some(g => g.at <= a.at)) fail.push(`adoption at ${a.at} came before any grade other than pending`);
        if (!String(a.signature).startsWith('-----BEGIN SSH SIGNATURE-----')) fail.push('adoption row holds no SSH signature');
        else if (!allowedSigners) unverified.push('adoption signature not verified: no --allowed-signers');
        else if (!verified(a.signature, h.id, allowedSigners, identity)) fail.push(`adoption signature does not verify for ${identity} over this spec hash in ${ADOPT_NAMESPACE}`);
      }
    }
    hypotheses.push({ id: h.id, verdict: fail.length ? 'FAIL' : unverified.length ? 'UNVERIFIED' : legacy.length ? 'LEGACY' : 'PASS', reasons: [...fail, ...unverified, ...legacy] });
  }
  return { rules, hypotheses };
}

const isMain = (() => { try { return realpathSync(process.argv[1] ?? '') === realpathSync(fileURLToPath(import.meta.url)); } catch { return false; } })();
if (isMain) {
  const args = process.argv.slice(2), flag = name => { const i = args.indexOf(name); return i >= 0 ? args[i + 1] : null; };
  const file = args.find((a, i) => !a.startsWith('--') && !['--allowed-signers', '--identity'].includes(args[i - 1]));
  if (!file) { console.error('usage: check-order.mjs <series.sqlite> [--allowed-signers <file>] [--identity owner] [--require-pinned]'); process.exit(2); }
  const pinnedKey = join(PINNED_DIR, 'allowed_signers');
  const allowedSigners = flag('--allowed-signers') ?? (existsSync(pinnedKey) ? pinnedKey : null), identity = flag('--identity') ?? 'owner';
  const self = fileURLToPath(import.meta.url);
  console.log(`check-order.mjs sha256 ${fileHash(self)}`);
  console.log(`database ${file} sha256 ${fileHash(file)}`);
  console.log(allowedSigners ? `allowed_signers ${allowedSigners} sha256 ${fileHash(allowedSigners)}` : 'allowed_signers none: adoption signatures are UNVERIFIED');
  let notPinned = false;
  if (args.includes('--require-pinned')) {
    // The checker's whole package (web/research), since it imports modules from across it.
    const trusted = [['checker', dirname(dirname(self)), true], ['allowed_signers', allowedSigners, false], ['node', process.execPath, false], ['ssh-keygen', SSH_KEYGEN, false]];
    for (const [what, path, tree] of trusted) {
      const problems = path ? unpinned(path, { tree }) : ['none given and none installed'];
      notPinned ||= problems.length > 0;
      console.log(problems.length ? `NOT PINNED  ${what} ${path ?? ''}\n${problems.slice(0, 5).map(p => `      ${p}`).join('\n')}${problems.length > 5 ? `\n      and ${problems.length - 5} more` : ''}` : `PINNED      ${what} ${realpathSync(path)}`);
    }
  }
  const db = new DatabaseSync(file, { readOnly: true });
  try {
    const { rules, hypotheses } = checkOrder(db, { allowedSigners, identity });
    console.log(rules.length ? `FAIL  rules\n${rules.map(r => `      ${r}`).join('\n')}` : 'PASS  rules: every trigger of the order is installed as the current code writes it');
    for (const h of hypotheses) console.log(`${h.verdict.padEnd(10)}${h.id}${h.reasons.length ? `\n${h.reasons.map(r => `      ${r}`).join('\n')}` : ''}`);
    process.exitCode = rules.length || hypotheses.some(h => h.verdict === 'FAIL') ? 1 : notPinned ? 4 : hypotheses.some(h => h.verdict === 'UNVERIFIED') ? 3 : 0;
  } finally { db.close(); }
}
