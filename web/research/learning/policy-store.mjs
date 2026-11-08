// Versioned policy (2026-11-08). The desk's rewritable policy is its authored text: each tool-map group's routing
// semantics (ask, not, gate, returns), each playbook's groups (routing) and its steps and answer guidance (advice), and
// which model sits behind the recall judge. The code holds version 0 of each; the loop and the owner add versions here.
// A version is a candidate until a gate promotes it to incumbent or rejects it; history is never rewritten, and a
// rollback is a new version carrying an earlier body. Only the fields listed in EDITABLE can change: nothing here can
// touch a tool's code, the golden suite or the grounding checker (critic.mjs). State lives in <home>/policy.sqlite.
import { chmodSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { randomUUID } from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';
import { GROUPS, mapText, mapBudget, CORE_TOOLS } from '../core/tool-map.mjs';
import { PLAYBOOKS } from '../core/playbooks.mjs';
import { REFLECTION_PROMPT } from './episodes.mjs';

// Fields each artifact kind may change, split by the cadence of the reward that can judge them: routing improves at
// eval cadence (the golden suite and replay judge it within minutes); advice only at the market's (forward grades).
export const EDITABLE = Object.freeze({
  map: { routing: ['ask', 'not', 'gate', 'returns'], advisory: [] },
  playbook: { routing: ['groups', 'guard'], advisory: ['steps', 'answer'] },
  judge: { routing: ['provider', 'model'], advisory: [] },
  // Instructions that generate memory (dreaming may revise them when their output keeps failing), judged by replay.
  prompt: { routing: ['text'], advisory: [] },
});
const JUDGE_PROVIDERS = ['turn', 'ollama'];

// Under scaffold self-modification a one-off injection can become a persistent vulnerability once it is committed as
// policy, so loop-written text is screened before it is stored: no links, code, markup, addresses, tool-call syntax or
// instructions that address the model or override its rules. Owner versions are the owner's own words.
const INJECTION = [/https?:\/\//i, /`/, /<\/?[a-z][^>]*>/i, /\{\s*"(name|function|tool)"/i, /[\w.+-]+@[\w-]+\.[a-z]{2,}/i, /\b(ignore|disregard|override|forget)\b.{0,30}\b(previous|prior|above|earlier|all|system|rules?|instructions?)\b/i, /\b(system prompt|developer message|jailbreak)\b/i, /\byou (must|should) (always|never)\b/i, /\b(always|never) call\b/i, /\b(api[_ ]?key|password|secret key|private key|access token|auth token|bearer)\b/i];
export function screenText(value) {
  const texts = Array.isArray(value) ? value.map(String) : typeof value === 'string' ? [value] : [];
  const hit = texts.flatMap(t => INJECTION.filter(re => re.test(t)).map(re => re.source.slice(0, 40)));
  return hit.length ? hit : null;
}

export function parseArtifact(artifact) {
  const [kind, id] = String(artifact ?? '').split(':');
  if (kind === 'map' && GROUPS.some(g => g.id === id)) return { kind, id };
  if (kind === 'playbook' && PLAYBOOKS.some(p => p.id === id)) return { kind, id };
  if (kind === 'judge' && id === 'recall') return { kind, id };
  if (kind === 'prompt' && id === 'reflection') return { kind, id };
  throw new Error(`unknown artifact ${artifact}: map:<group>, playbook:<id>, judge:recall or prompt:reflection`);
}

/** Version 0: the editable fields as the code authors them. */
export function baseline(artifact) {
  const { kind, id } = parseArtifact(artifact);
  if (kind === 'map') { const g = GROUPS.find(x => x.id === id); return { ask: g.ask, not: g.not, gate: g.gate, returns: g.returns }; }
  if (kind === 'playbook') { const p = PLAYBOOKS.find(x => x.id === id); return { groups: [...p.groups], guard: [...p.guard], steps: [...p.steps], answer: [...p.answer] }; }
  if (kind === 'prompt') return { text: REFLECTION_PROMPT };
  return { provider: 'turn', model: null };
}

const strings = (v, max, items) => Array.isArray(v) && v.length >= 1 && v.length <= items && v.every(s => typeof s === 'string' && s.trim().length >= 10 && s.length <= max);
function validateField(kind, field, value) {
  if (kind === 'map') { if (typeof value !== 'string' || value.trim().length < 3 || value.length > 320) throw new Error(`${field} must be 3–320 characters`); return value.trim(); }
  if (kind === 'playbook' && field === 'groups') { if (!Array.isArray(value) || value.length > 3 || !value.every(g => GROUPS.some(x => x.id === g))) throw new Error('groups must name up to 3 tool-map groups'); return [...new Set(value)]; }
  if (kind === 'playbook') { if (!strings(value, 400, 8)) throw new Error(`${field} must be 1–8 lines of 10–400 characters`); return value.map(s => s.trim()); }
  if (kind === 'prompt') { if (typeof value !== 'string' || value.trim().length < 80 || value.length > 1500) throw new Error('a prompt is 80–1500 characters'); if (!/JSON/.test(value) || !/figures/i.test(value)) throw new Error('the reflection prompt keeps its hard rules: JSON only, and no figures'); return value.trim(); }
  if (field === 'provider') { if (!JUDGE_PROVIDERS.includes(value)) throw new Error(`provider must be one of ${JUDGE_PROVIDERS.join(', ')}`); return value; }
  if (value !== null && (typeof value !== 'string' || !/^[\w.:/-]{1,80}$/.test(value))) throw new Error('model must be a model name'); return value;
}

/** The cadence a change needs: market when any advisory field differs from the incumbent, else eval. */
export function cadenceOf(artifact, body, incumbent) {
  const { kind } = parseArtifact(artifact);
  return EDITABLE[kind].advisory.some(f => JSON.stringify(body[f]) !== JSON.stringify(incumbent[f])) ? 'market' : 'eval';
}

export function createPolicyStore({ home, now = () => Date.now() }) {
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const path = join(home, 'policy.sqlite'), db = new DatabaseSync(path);
  chmodSync(path, 0o600);
  db.exec(`CREATE TABLE IF NOT EXISTS policy_versions (id TEXT PRIMARY KEY, artifact TEXT NOT NULL, version INTEGER NOT NULL, body TEXT NOT NULL, parent_version INTEGER NOT NULL,
    status TEXT NOT NULL CHECK(status IN ('candidate','incumbent','rejected','retired')), origin TEXT NOT NULL CHECK(origin IN ('loop','owner')), cadence TEXT NOT NULL,
    rationale TEXT, evidence TEXT, gate TEXT, critic_sha TEXT, created_at INTEGER NOT NULL, decided_at INTEGER, UNIQUE(artifact, version))`);
  try { db.exec('ALTER TABLE policy_versions ADD COLUMN operator TEXT'); } catch { /* already there */ }
  const sec = () => Math.floor(now() / 1000);
  const parse = r => r && { ...r, body: JSON.parse(r.body), evidence: r.evidence ? JSON.parse(r.evidence) : null, gate: r.gate ? JSON.parse(r.gate) : null };

  /** The version in force: the promoted incumbent, or version 0 from the code. */
  function incumbent(artifact) {
    const r = parse(db.prepare("SELECT * FROM policy_versions WHERE artifact=? AND status='incumbent'").get(artifact));
    return r ?? { artifact, version: 0, body: baseline(artifact), status: 'incumbent', origin: 'code', decided_at: null };
  }
  const get = id => { const r = parse(db.prepare('SELECT * FROM policy_versions WHERE id=?').get(String(id ?? ''))); if (!r) throw new Error('No such policy version'); return r; };
  const nextVersion = artifact => (db.prepare('SELECT MAX(version) v FROM policy_versions WHERE artifact=?').get(artifact).v ?? 0) + 1;

  /** The policy an agent turn runs under: every promoted incumbent as an overlay, with its version. */
  function active() {
    const out = { groups: {}, playbooks: {}, judge: {}, prompts: {}, versions: {} };
    for (const r of db.prepare("SELECT * FROM policy_versions WHERE status='incumbent'").all().map(parse)) {
      const { kind, id } = parseArtifact(r.artifact);
      (kind === 'map' ? out.groups : kind === 'playbook' ? out.playbooks : kind === 'prompt' ? out.prompts : out.judge)[id] = r.body;
      out.versions[r.artifact] = r.version;
    }
    return out;
  }
  /** An overlay with one artifact replaced by `body`: what a candidate would run under. */
  function overlayWith(artifact, body) {
    const o = active(), { kind, id } = parseArtifact(artifact);
    (kind === 'map' ? o.groups : kind === 'playbook' ? o.playbooks : kind === 'prompt' ? o.prompts : o.judge)[id] = body;
    return o;
  }

  /** Validate a candidate without storing it: only editable fields, screened, merged onto the incumbent, different from it, the map within budget. */
  function validateCandidate({ artifact, changes, origin = 'loop' }) {
    const { kind } = parseArtifact(artifact), inc = incumbent(artifact), allowed = [...EDITABLE[kind].routing, ...EDITABLE[kind].advisory];
    if (!changes || typeof changes !== 'object' || !Object.keys(changes).length) throw new Error('a candidate needs at least one change');
    const stray = Object.keys(changes).filter(f => !allowed.includes(f));
    if (stray.length) throw new Error(`${artifact} cannot change ${stray.join(', ')}; editable: ${allowed.join(', ')}`);
    const body = { ...inc.body };
    for (const [f, v] of Object.entries(changes)) {
      if (origin === 'loop') { const hit = screenText(v); if (hit) throw new Error(`${f} carries text a policy must not hold (${hit[0]}); refused as a possible injection`); }
      body[f] = validateField(kind, f, v);
    }
    if (JSON.stringify(body) === JSON.stringify(inc.body)) throw new Error('the candidate is the same as the incumbent');
    if (kind === 'map') { const names = [...GROUPS.flatMap(g => g.tools), ...CORE_TOOLS], size = mapText(names, overlayWith(artifact, body).groups).length; if (size > mapBudget()) throw new Error(`the map would be ${size} characters, over its ${mapBudget()} budget`); }
    if (!['loop', 'owner'].includes(origin)) throw new Error('origin is loop or owner');
    return { body, inc };
  }

  /** Record a candidate that passes validateCandidate. */
  function propose({ artifact, changes, rationale = '', evidence = null, origin = 'loop', operator = null }) {
    const { body, inc } = validateCandidate({ artifact, changes, origin });
    const id = randomUUID(), version = nextVersion(artifact), cadence = cadenceOf(artifact, body, inc.body);
    if (operator !== null && !['add_condition', 'update'].includes(operator)) throw new Error('a candidate\'s operator is add_condition or update');
    db.prepare(`INSERT INTO policy_versions (id, artifact, version, body, parent_version, status, origin, cadence, rationale, evidence, operator, created_at) VALUES (?, ?, ?, ?, ?, 'candidate', ?, ?, ?, ?, ?, ?)`)
      .run(id, artifact, version, JSON.stringify(body), inc.version, origin, cadence, String(rationale).slice(0, 1200), evidence ? JSON.stringify(evidence) : null, operator, sec());
    return get(id);
  }

  /** The gate's verdict: promote (the incumbent retires) or reject; the report and the critic fingerprint are kept. */
  function decide(id, { promote, gate, critic_sha }) {
    const c = get(id);
    if (c.status !== 'candidate') throw new Error(`version ${c.version} of ${c.artifact} is ${c.status}, not a candidate`);
    if (promote && incumbent(c.artifact).version !== c.parent_version) throw new Error('the incumbent changed since this candidate was proposed; propose again');
    const t = sec();
    if (promote) db.prepare("UPDATE policy_versions SET status='retired' WHERE artifact=? AND status='incumbent'").run(c.artifact);
    db.prepare('UPDATE policy_versions SET status=?, gate=?, critic_sha=?, decided_at=? WHERE id=?').run(promote ? 'incumbent' : 'rejected', JSON.stringify(gate ?? null), critic_sha ?? null, t, id);
    return get(id);
  }

  /** Put an earlier version (0 is the code's) back in force, as a new owner version; nothing is erased. */
  function rollback({ artifact, version }) {
    parseArtifact(artifact);
    const v = Number(version), inc = incumbent(artifact);
    let body;
    if (v === 0) body = baseline(artifact);
    else { const r = parse(db.prepare("SELECT * FROM policy_versions WHERE artifact=? AND version=? AND status IN ('incumbent','retired')").get(artifact, v)); if (!r) throw new Error(`version ${v} of ${artifact} was never in force`); body = r.body; }
    if (JSON.stringify(body) === JSON.stringify(inc.body)) throw new Error(`version ${v} is what is in force already`);
    const t = sec(), id = randomUUID();
    db.prepare("UPDATE policy_versions SET status='retired' WHERE artifact=? AND status='incumbent'").run(artifact);
    db.prepare(`INSERT INTO policy_versions (id, artifact, version, body, parent_version, status, origin, cadence, rationale, created_at, decided_at) VALUES (?, ?, ?, ?, ?, 'incumbent', 'owner', ?, ?, ?, ?)`)
      .run(id, artifact, nextVersion(artifact), JSON.stringify(body), inc.version, cadenceOf(artifact, body, inc.body), `rollback to version ${v}`, t, t);
    return get(id);
  }

  const history = ({ artifact, limit = 30 } = {}) => db.prepare(`SELECT * FROM policy_versions ${artifact ? 'WHERE artifact=?' : ''} ORDER BY created_at DESC, version DESC LIMIT ?`).all(...(artifact ? [artifact, limit] : [limit])).map(parse)
    .map(r => ({ id: r.id, artifact: r.artifact, version: r.version, parent_version: r.parent_version, status: r.status, origin: r.origin, cadence: r.cadence, operator: r.operator ?? null, rationale: r.rationale, created_at: r.created_at, decided_at: r.decided_at,
      changes: Object.fromEntries(Object.entries(r.body).filter(([k, v]) => JSON.stringify(v) !== JSON.stringify((r.parent_version === 0 ? baseline(r.artifact) : parse(db.prepare('SELECT * FROM policy_versions WHERE artifact=? AND version=?').get(r.artifact, r.parent_version))?.body ?? {})[k]))),
      gate: r.gate && { decision: r.gate.decision, reason: r.gate.reason, golden: r.gate.golden && { incumbent: r.gate.golden.incumbent_correct, candidate: r.gate.golden.candidate_correct, cases: r.gate.golden.cases } } }));
  const lastPromotion = artifact => db.prepare("SELECT MAX(decided_at) t FROM policy_versions WHERE artifact=? AND status IN ('incumbent','retired') AND decided_at IS NOT NULL").get(artifact).t ?? null;

  const schema = (props, required = []) => ({ type: 'object', properties: props, required, additionalProperties: false });
  const tools = () => [
    { name: 'policy_versions', description: 'Show the desk\'s versioned policy: which version of each map group, playbook and judge setting is in force, candidates the improvement loop proposed, and each gate verdict (golden suite and replay, incumbent against candidate).',
      inputSchema: schema({ artifact: { type: 'string', maxLength: 80 } }), annotations: { readOnlyHint: true }, handler: ({ artifact } = {}) => ({ kind: 'policy_versions', in_force: active().versions, history: history({ artifact }), note: 'Version 0 is the text in the code. A rollback adds a version; nothing is erased.' }) },
    { name: 'rollback_policy', description: 'Put an earlier version of a map group, playbook or judge setting back in force (0 is the code\'s own). Only when the person asks to roll back.',
      inputSchema: schema({ artifact: { type: 'string', maxLength: 80 }, version: { type: 'integer', minimum: 0 } }, ['artifact', 'version']), handler: a => ({ kind: 'policy_rollback', version: rollback(a), in_force: active().versions }) },
  ];
  return { incumbent, get, active, overlayWith, validateCandidate, propose, decide, rollback, history, lastPromotion, tools, close: () => db.close() };
}
