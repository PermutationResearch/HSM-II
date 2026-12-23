#!/usr/bin/env node
// The critic as governed infrastructure (2026-11-08). The golden suite (routing cases, golden questions) and the
// grounding checker decide whether a policy candidate is better. Inside a closed loop a critic is an attack surface,
// and the system's ceiling is its exploit-resistance, so the proposer and the accepter stay decoupled: the loop has no
// API that writes these files, each gate records the fingerprint it judged under, and a gate runs only under the
// fingerprint the owner last acknowledged with `node web/research/learning/critic.mjs ack` in their own terminal.
// The critic may evolve, monotonically: the golden suite is append-and-tighten-only. An acknowledgment that removes a
// case, changes a question or lets a case accept more tools or groups is refused, unless the owner names it as a
// correction with a reason (`--correct id="why"`). Every acknowledgment is appended to an audit trail with what was
// added, tightened and corrected. Files: <home>/critic-ack.json and <home>/critic-audit.jsonl (both 0600).
import { createHash } from 'node:crypto';
import { readFileSync, writeFileSync, appendFileSync, existsSync, chmodSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { ROUTING_CASES } from '../eval/routing-eval.mjs';

export const CRITIC_FILES = Object.freeze(['eval/routing-eval.mjs', 'eval/golden-questions.mjs', 'eval/golden-tasks.mjs', 'eval/product-cases.mjs', 'core/grounded-numbers.mjs', 'core/numeric-grounding.mjs']);
const PKG = fileURLToPath(new URL('../', import.meta.url));

/** The fingerprint of the critic as it is on disk: each file's hash, and one hash over them. */
export function criticFingerprint(root = PKG) {
  const files = CRITIC_FILES.map(path => ({ path, sha256: createHash('sha256').update(readFileSync(join(root, path))).digest('hex') }));
  return { files, sha256: createHash('sha256').update(JSON.stringify(files)).digest('hex') };
}

const snapshotOf = cases => cases.map(k => ({ id: k.id, question: k.question, tools: [...k.tools].sort(), groups: [...k.groups].sort() }));

/** How the golden cases moved: added and tightened are monotone; anything else loosens and needs a named correction. */
export function compareCases(before, after) {
  const prev = new Map(before.map(k => [k.id, k])), cur = new Map(after.map(k => [k.id, k])), added = [], tightened = [], loosened = [];
  for (const [id, k] of prev) {
    const n = cur.get(id);
    if (!n) { loosened.push({ id, why: 'removed' }); continue; }
    if (n.question !== k.question) loosened.push({ id, why: 'question changed' });
    const wider = f => n[f].some(x => !k[f].includes(x)), narrower = f => n[f].length < k[f].length && n[f].every(x => k[f].includes(x));
    if (wider('tools')) loosened.push({ id, why: 'accepts more tools' });
    if (wider('groups')) loosened.push({ id, why: 'accepts more groups' });
    if (!wider('tools') && !wider('groups') && n.question === k.question && (narrower('tools') || narrower('groups'))) tightened.push(id);
  }
  for (const id of cur.keys()) if (!prev.has(id)) added.push(id);
  return { added, tightened, loosened };
}

export function createCritic({ home, root = PKG, cases = () => ROUTING_CASES, now = () => Date.now() }) {
  const ackPath = join(home, 'critic-ack.json'), auditPath = join(home, 'critic-audit.jsonl');
  const acknowledged = () => (existsSync(ackPath) ? JSON.parse(readFileSync(ackPath, 'utf8')) : null);
  /** Whether a gate may run: the critic on disk must be the one the owner acknowledged. */
  function check() {
    const current = criticFingerprint(root), ack = acknowledged();
    if (!ack) return { ok: false, sha256: current.sha256, reason: 'the owner has not acknowledged the critic yet: run `node web/research/learning/critic.mjs ack` in a terminal' };
    if (ack.sha256 !== current.sha256) {
      const changed = current.files.filter(f => ack.files.find(a => a.path === f.path)?.sha256 !== f.sha256).map(f => f.path);
      return { ok: false, sha256: current.sha256, changed, reason: `the critic changed since the owner acknowledged it (${changed.join(', ')}); the owner reviews and runs \`node web/research/learning/critic.mjs ack\`` };
    }
    return { ok: true, sha256: current.sha256, acknowledged_at: ack.at };
  }
  /** What an acknowledgment now would record: the case movement against the last acknowledged snapshot. */
  const pending = () => { const ack = acknowledged(); return ack?.cases ? compareCases(ack.cases, snapshotOf(cases())) : { added: snapshotOf(cases()).map(k => k.id), tightened: [], loosened: [], first: true }; };

  /** For the owner's terminal only; nothing in the loop or the agent's tools calls this. */
  function acknowledge({ corrections = {} } = {}) {
    const ack = acknowledged(), move = pending(), unnamed = move.loosened.filter(l => !String(corrections[l.id] ?? '').trim());
    if (unnamed.length) throw new Error(`the golden suite is append-and-tighten-only; these changes loosen it: ${unnamed.map(l => `${l.id} (${l.why})`).join(', ')}. If a case was wrong, name it: --correct ${unnamed[0].id}="why"`);
    mkdirSync(home, { recursive: true, mode: 0o700 });
    const f = criticFingerprint(root), at = Math.floor(now() / 1000);
    writeFileSync(ackPath, JSON.stringify({ ...f, cases: snapshotOf(cases()), at }, null, 1) + '\n', { mode: 0o600 });
    chmodSync(ackPath, 0o600);
    const entry = { at, sha256: f.sha256, previous_sha256: ack?.sha256 ?? null, files_changed: ack ? f.files.filter(x => ack.files.find(a => a.path === x.path)?.sha256 !== x.sha256).map(x => x.path) : f.files.map(x => x.path), ...move, corrections: move.loosened.map(l => ({ ...l, reason: String(corrections[l.id]).slice(0, 300) })) };
    appendFileSync(auditPath, JSON.stringify(entry) + '\n', { mode: 0o600 });
    chmodSync(auditPath, 0o600);
    return entry;
  }
  const audit = () => (existsSync(auditPath) ? readFileSync(auditPath, 'utf8').trim().split('\n').filter(Boolean).map(l => JSON.parse(l)) : []);
  return { check, acknowledged, pending, acknowledge, audit, fingerprint: () => criticFingerprint(root) };
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const { researchHome } = await import('../core/research-home.mjs');
  const critic = createCritic({ home: researchHome() }), [cmd, ...rest] = process.argv.slice(2);
  if (cmd === 'ack') {
    const corrections = Object.fromEntries(rest.filter(a => a.startsWith('--correct')).map(a => a.replace(/^--correct=?/, '')).map(a => [a.split('=')[0], a.split('=').slice(1).join('=').replace(/^"|"$/g, '')]));
    try { const e = critic.acknowledge({ corrections }); console.log(`acknowledged ${e.sha256.slice(0, 12)}: files ${e.files_changed.join(', ') || 'unchanged'}; cases +${e.added.length} added, ${e.tightened.length} tightened, ${e.corrections.length} corrected`); }
    catch (err) { console.error(err.message); process.exit(1); }
  } else if (cmd === 'audit') for (const e of critic.audit()) console.log(`${new Date(e.at * 1000).toISOString()} ${e.sha256.slice(0, 12)} +${e.added.length} tightened ${e.tightened.length} corrected ${e.corrections.map(c => `${c.id}: ${c.reason}`).join('; ') || 0}`);
  else { const c = critic.check(), p = critic.pending(); console.log(c.ok ? `critic acknowledged (${c.sha256.slice(0, 12)})` : c.reason); if (!c.ok) console.log(`an acknowledgment now would record: ${p.added.length} added, ${p.tightened.length} tightened, ${p.loosened.length} loosening (${p.loosened.map(l => `${l.id}: ${l.why}`).join(', ') || 'none'})`); process.exit(c.ok ? 0 : 1); }
}
