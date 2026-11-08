#!/usr/bin/env node
// The critic, held outside the improvement loop (2026-11-08). The golden suite (routing cases, golden questions) and
// the grounding checker decide whether a policy candidate is better; a loop that could rewrite them would grade its own
// homework, and every later "improvement" would be fiction. So: the loop has no API that writes these files, each gate
// records the fingerprint it judged under, and a gate refuses to run unless that fingerprint is the one the owner last
// acknowledged with `node web/research/learning/critic.mjs ack` in their own terminal. Changing the grader is fine; doing
// it silently is not. The acknowledgment lives in <home>/critic-ack.json (0600).
import { createHash } from 'node:crypto';
import { readFileSync, writeFileSync, existsSync, chmodSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

export const CRITIC_FILES = Object.freeze(['eval/routing-eval.mjs', 'eval/golden-questions.mjs', 'core/grounded-numbers.mjs', 'core/numeric-grounding.mjs']);
const PKG = fileURLToPath(new URL('../', import.meta.url));

/** The fingerprint of the critic as it is on disk: each file's hash, and one hash over them. */
export function criticFingerprint(root = PKG) {
  const files = CRITIC_FILES.map(path => ({ path, sha256: createHash('sha256').update(readFileSync(join(root, path))).digest('hex') }));
  return { files, sha256: createHash('sha256').update(JSON.stringify(files)).digest('hex') };
}

export function createCritic({ home, root = PKG, now = () => Date.now() }) {
  const ackPath = join(home, 'critic-ack.json');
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
  return { check, acknowledged, fingerprint: () => criticFingerprint(root),
    /** For the owner's terminal only; nothing in the loop or the agent's tools calls this. */
    acknowledge: () => { mkdirSync(home, { recursive: true, mode: 0o700 }); const f = criticFingerprint(root); writeFileSync(ackPath, JSON.stringify({ ...f, at: Math.floor(now() / 1000) }, null, 1) + '\n', { mode: 0o600 }); chmodSync(ackPath, 0o600); return f; } };
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const { researchHome } = await import('../core/research-home.mjs');
  const critic = createCritic({ home: researchHome() }), [cmd] = process.argv.slice(2);
  if (cmd === 'ack') { const before = critic.check(), f = critic.acknowledge(); console.log(before.ok ? 'critic unchanged; acknowledgment renewed' : `acknowledged: ${before.changed?.join(', ') || 'first acknowledgment'}`); for (const x of f.files) console.log(`  ${x.sha256.slice(0, 12)}  ${x.path}`); }
  else { const c = critic.check(); console.log(c.ok ? `critic acknowledged (${c.sha256.slice(0, 12)})` : c.reason); process.exit(c.ok ? 0 : 1); }
}
