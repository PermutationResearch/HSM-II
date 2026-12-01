#!/usr/bin/env node
// Adopting a frozen candidate spec (2026-11-18). This is the owner's act and only the owner's: it is a command run by
// hand in a terminal, never a tool, and nothing in the research chat calls it. A candidate the finder found stays a
// candidate, whatever its numbers, until its frozen spec is adopted here.
//
//   node web/research/series/adopt-spec.mjs                 lists frozen candidate specs
//   node web/research/series/adopt-spec.mjs <id>            shows one with the numbers it was frozen with
//   node web/research/series/adopt-spec.mjs <id> --adopt    signs its hash with your key (Touch ID) and adopts it
//   ... --signature <file>    adopts with a signature made elsewhere instead of signing here
//   ... --key <file>          the signing key (default ~/.ssh/id_ecdsa_sk_rk, the Secure Enclave key)
//   ... --provider <lib|none> the security-key library ssh-keygen signs through (default /usr/lib/ssh-keychain.dylib)
//   ... --allowed-signers <f> the public key a signature must verify against (default the pinned one)
//   ... --home <dir>          a research home other than the default
//
// Since 2026-11-22 an adoption needs a graded candidate (a grade other than pending) and the owner's SSH signature
// over the spec's hash: the message is the 64-character hash alone, no newline, signed in the namespace
// hsm-research-adopt. The key needs Touch ID for every signature, so no program can sign on its own; that press is the
// owner's act. Adoptions are append-only, so this command checks the candidate before asking for Touch ID and verifies
// the signature against the pinned public key before storing it. series/check-order.mjs verifies it again. The
// database refuses an adoption any other way (order-rules.mjs).
import { spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { DatabaseSync } from 'node:sqlite';
import { researchHome } from '../core/research-home.mjs';
import { orderRules } from './order-rules.mjs';

export const ADOPT_NAMESPACE = 'hsm-research-adopt';
/** Where the owner installs the checker and the pinned key (scripts/install-order-checker.sh). */
export const PINNED_DIR = '/usr/local/share/hsm-research-order';
// By absolute path: a PATH lookup would let anything earlier on PATH answer for it, or sign for it.
export const SSH_KEYGEN = '/usr/bin/ssh-keygen';
const SE_KEY = join(homedir(), '.ssh', 'id_ecdsa_sk_rk'), SE_PROVIDER = '/usr/lib/ssh-keychain.dylib';

/** Whether `signature` is `identity`'s SSH signature over `hash` (no newline) in the adoption namespace. */
export function verifySignature(signature, hash, allowedSigners, identity = 'owner') {
  const dir = mkdtempSync(join(tmpdir(), 'adopt-verify-'));
  try {
    writeFileSync(join(dir, 'sig'), signature);
    return spawnSync(SSH_KEYGEN, ['-Y', 'verify', '-f', allowedSigners, '-I', identity, '-n', ADOPT_NAMESPACE, '-s', join(dir, 'sig')], { input: hash, encoding: 'utf8' }).status === 0;
  } finally { rmSync(dir, { recursive: true, force: true }); }
}

/** Sign a spec hash with the owner's key. With the Secure Enclave key this shows a Touch ID prompt and waits. */
export function signSpec(id, { key = SE_KEY, provider = SE_PROVIDER } = {}) {
  const run = spawnSync(SSH_KEYGEN, ['-q', '-Y', 'sign', '-n', ADOPT_NAMESPACE, '-f', key, ...(provider ? ['-w', provider] : [])], { input: id, encoding: 'utf8', stdio: ['pipe', 'pipe', 'pipe'] });
  if (run.status !== 0 || !run.stdout.startsWith('-----BEGIN SSH SIGNATURE-----')) throw new Error(`Signing with ${key} failed: ${(run.stderr || run.error?.message || 'no signature').trim()}`);
  return run.stdout;
}

const read = row => ({ id: row.id, statement: row.statement, frozen_at: new Date(row.frozen_at).toISOString(), adopted_at: row.adopted_at === null ? null : new Date(row.adopted_at).toISOString(), spec: JSON.parse(row.spec), in_sample: JSON.parse(row.in_sample), last_grade: row.last_grade ? JSON.parse(row.last_grade) : null });
/** The frozen candidate specs in a series database, newest first. */
export function candidateSpecs(db) { return db.prepare('SELECT * FROM hypotheses ORDER BY frozen_at DESC').all().map(read).filter(h => h.spec.type === 'candidate'); }
/** The row of a graded candidate spec not yet adopted; throws for anything else. */
export function adoptable(db, id) {
  const row = db.prepare('SELECT * FROM hypotheses WHERE id=?').get(String(id ?? ''));
  if (!row) throw new Error(`No frozen spec ${id}`);
  const spec = read(row);
  if (spec.spec.type !== 'candidate') throw new Error(`${id} is a hit-rate hypothesis, not a candidate spec`);
  if (spec.adopted_at) throw new Error(`${id} was already adopted on ${spec.adopted_at}`);
  if (row.status !== 'graded') throw new Error(`${id} has no grade other than pending yet; grade it on bars after its freeze first`);
  return row;
}
/** Adopts one graded candidate spec with the owner's signature over its hash. Refuses anything else, and a second adoption. */
export function adoptSpec(db, id, signature, now = () => Date.now()) {
  const row = adoptable(db, id);
  if (!String(signature ?? '').startsWith('-----BEGIN SSH SIGNATURE-----')) throw new Error(`An adoption needs an SSH signature over ${id} (namespace ${ADOPT_NAMESPACE})`);
  db.prepare('INSERT INTO adoptions (hypothesis_id, spec_sha256, signature, at) VALUES (?, ?, ?, ?)').run(row.id, row.id, String(signature), now());
  return read(db.prepare('SELECT * FROM hypotheses WHERE id=?').get(row.id));
}
/** The order's rules, installed on a home whose series database has a register; refuses a home from before it. */
function withRules(db) {
  if (!db.prepare("SELECT 1 FROM sqlite_master WHERE name='preregistrations'").get()) throw new Error('This research home has no register yet; open it with the workspace once, then adopt');
  orderRules(db);
}

const isMain = (() => { try { return realpathSync(process.argv[1] ?? '') === realpathSync(fileURLToPath(import.meta.url)); } catch { return false; } })();
if (isMain) {
  const args = process.argv.slice(2), VALUED = ['--home', '--signature', '--key', '--provider', '--allowed-signers'];
  const flag = name => { const i = args.indexOf(name); return i >= 0 ? args[i + 1] ?? '' : null; };
  const home = flag('--home') !== null ? resolve(flag('--home')) : researchHome(), id = args.find((a, i) => !a.startsWith('--') && !VALUED.includes(args[i - 1])), file = join(home, 'series.sqlite');
  if (!existsSync(file)) { console.error(`No series database at ${file}`); process.exit(1); }
  const db = new DatabaseSync(file);
  try {
    if (!db.prepare('PRAGMA table_info(hypotheses)').all().some(c => c.name === 'adopted_at')) throw new Error('This research home has no frozen candidate specs yet');
    withRules(db);
    if (!id) { const all = candidateSpecs(db); console.log(all.length ? all.map(h => `${h.adopted_at ? 'adopted ' : 'frozen  '} ${h.id}  ${h.spec.candidate_id}  ${h.statement}`).join('\n') : 'No frozen candidate specs.'); }
    else if (!args.includes('--adopt')) { const h = candidateSpecs(db).find(x => x.id === id); if (!h) throw new Error(`No frozen candidate spec ${id}`); console.log(JSON.stringify(h, null, 1)); console.log(`\nStill a candidate. To adopt it (Touch ID; approve only a prompt you started):\n  node web/research/series/adopt-spec.mjs ${id} --adopt`); }
    else {
      const allowed = flag('--allowed-signers') ?? join(PINNED_DIR, 'allowed_signers');
      if (!existsSync(allowed)) throw new Error(`No pinned public key at ${allowed}: install it with web/research/scripts/install-order-checker.sh, or pass --allowed-signers`);
      adoptable(db, id);
      const provider = flag('--provider');
      const signature = flag('--signature') !== null ? readFileSync(flag('--signature'), 'utf8')
        : (console.error(`Signing ${id} — confirm with Touch ID.`), signSpec(id, { key: flag('--key') ?? SE_KEY, provider: provider === 'none' ? null : provider ?? SE_PROVIDER }));
      if (!verifySignature(signature, id, allowed)) throw new Error(`The signature does not verify against ${allowed} for owner over ${id}; nothing was stored`);
      const h = adoptSpec(db, id, signature);
      console.log(`Adopted ${h.id} (${h.spec.candidate_id}) at ${h.adopted_at}: ${h.statement}`);
    }
  } catch (error) { console.error(error.message); process.exitCode = 1; } finally { db.close(); }
}
