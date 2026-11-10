// Playbooks (2026-11-08): one SKILL.md per playbook in web/research/playbooks/<id>/, plain markdown in the format of a
// disciplined agent skill, so a playbook is diffable, reviewable and still usable pasted into a bare chat. The
// frontmatter is the routing annotation: name, a description that says what the playbook does, when to use it
// ("Use when …") and when not ("Not for …"), its tool-map groups and the patterns that select it. The body carries the
// behavior: a guard with its false-start cost, a state block, steps, evaluation rules, the answer's shape, a completion
// pass that loops back instead of forward, and the commands the person may use. This module reads the files; it holds
// no playbook text. Selection is deterministic (patterns over the question, ties to the declared order), with no model
// call, and one playbook is injected per turn as a system message after the main prompt.
import { readdirSync, readFileSync, existsSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

export const PLAYBOOK_DIR = fileURLToPath(new URL('../playbooks/', import.meta.url));
const SECTIONS = ['guard', 'state', 'steps', 'evaluation', 'answer', 'completion', 'commands'];

/** List items of a section: "- x" or "1. x" lines, with continuation lines joined. */
const items = text => {
  const out = [];
  for (const line of String(text ?? '').split('\n')) {
    const m = /^\s*(?:-|\d+\.)\s+(.*)$/.exec(line);
    if (m) out.push(m[1].trim()); else if (line.trim() && out.length && /^\s{2,}\S/.test(line)) out[out.length - 1] += ` ${line.trim()}`;
  }
  return out;
};

/** One SKILL.md into a playbook; any missing part fails loudly, naming the file. */
export function parseSkill(text, file = 'SKILL.md') {
  const m = /^---\n([\s\S]*?)\n---\n([\s\S]*)$/.exec(String(text).replace(/\r\n/g, '\n'));
  if (!m) throw new Error(`${file}: no frontmatter`);
  const front = {};
  let key = null;
  for (const line of m[1].split('\n')) {
    const kv = /^([a-z_]+):\s*(.*)$/.exec(line), li = /^\s+-\s+(.*)$/.exec(line);
    if (kv) { key = kv[1]; front[key] = kv[2] === '' ? [] : kv[2].trim(); }
    else if (li && key && Array.isArray(front[key])) front[key].push(li[1].trim());
    else if (/^\s+\[\]\s*$/.test(line) && key) front[key] = [];
  }
  const body = {};
  for (const part of m[2].split(/^## /m).slice(1)) { const [head, ...rest] = part.split('\n'); body[head.trim().toLowerCase()] = rest.join('\n').trim(); }
  for (const f of ['name', 'description', 'title', 'order']) if (!front[f] || Array.isArray(front[f])) throw new Error(`${file}: frontmatter needs ${f}`);
  if (!/Use when/.test(front.description) || !/Not for/.test(front.description)) throw new Error(`${file}: the description needs its triggers ("Use when …") and its negative scope ("Not for …")`);
  for (const s of SECTIONS) if (!body[s]) throw new Error(`${file}: missing ## ${s[0].toUpperCase()}${s.slice(1)}`);
  const patterns = (front.patterns ?? []).map(p => { const r = /^\/(.*)\/([a-z]*)$/.exec(p); if (!r) throw new Error(`${file}: pattern ${p} is not /regex/flags`); return new RegExp(r[1], r[2]); });
  if (!patterns.length) throw new Error(`${file}: at least one pattern selects a playbook`);
  const state = /```state\n([\s\S]*?)```/.exec(body.state)?.[1]?.trim();
  if (!state) throw new Error(`${file}: the state section needs a \`\`\`state block`);
  const commands = items(body.commands).map(c => { const [name, ...d] = c.split(': '); return { name: name.trim(), description: d.join(': ').trim() }; });
  return Object.freeze({ id: front.name, title: front.title, description: front.description, order: Number(front.order), groups: Object.freeze(front.groups ?? []), patterns: Object.freeze(patterns),
    guard: Object.freeze(items(body.guard)), state, steps: Object.freeze(items(body.steps)), rules: Object.freeze(items(body.evaluation)), answer: Object.freeze(items(body.answer)),
    completion: Object.freeze(items(body.completion)), commands: Object.freeze(commands), file });
}

/** Every playbook folder, in declared order. */
export function loadPlaybooks(dir = PLAYBOOK_DIR) {
  const out = readdirSync(dir, { withFileTypes: true }).filter(d => d.isDirectory() && existsSync(join(dir, d.name, 'SKILL.md')))
    .map(d => { const p = parseSkill(readFileSync(join(dir, d.name, 'SKILL.md'), 'utf8'), `playbooks/${d.name}/SKILL.md`); if (p.id !== d.name) throw new Error(`playbooks/${d.name}/SKILL.md: name ${p.id} must match its folder`); return p; });
  return Object.freeze(out.sort((a, b) => a.order - b.order));
}

export const PLAYBOOKS = loadPlaybooks();

/** What the desk can do by playbook, read from the frontmatter: the capability map the launcher lists. */
export const playbookCatalog = () => PLAYBOOKS.map(p => ({ id: p.id, title: p.title, description: p.description, groups: p.groups, commands: p.commands }));

/** A playbook with its promoted version applied: groups and guard (routing), steps or answer (advisory); never its patterns. */
export function effectivePlaybook(playbook, overlay = {}) {
  const o = overlay[playbook?.id];
  if (!playbook || !o) return playbook;
  return { ...playbook, ...['groups', 'guard', 'steps', 'answer'].reduce((acc, f) => (Array.isArray(o[f]) ? { ...acc, [f]: o[f] } : acc), {}) };
}

/** The best playbook for a question, or null. The highest number of matching patterns wins; ties go to the declared order. */
export function selectPlaybook(question, overlay = {}) {
  const text = String(question || '');
  let best = null, bestScore = 0;
  for (const playbook of PLAYBOOKS) {
    const score = playbook.patterns.filter(p => p.test(text)).length;
    if (score > bestScore) { best = playbook; bestScore = score; }
  }
  return effectivePlaybook(best, overlay);
}

/** The system message that carries a playbook into a turn. */
export function playbookMessage(playbook) {
  if (!playbook) return null;
  const list = (xs, n = true) => xs.map((x, i) => `${n ? `${i + 1}.` : '-'} ${x}`).join('\n');
  return [`Playbook for this question: ${playbook.title}. Follow it unless the question clearly needs something else; if you must stop early, say what you checked and what is left.${playbook.groups.length ? ' Its tool groups are already loaded: call their tools directly; load_tools only for a group it lacks.' : ''}`,
    `Guard (before any step):\n${list(playbook.guard, false)}`,
    `State (keep it current; render it on "show state" or "save state", and when handing off):\n${playbook.state}`,
    `Steps:\n${list(playbook.steps)}`, `Evaluation:\n${list(playbook.rules ?? [], false)}`, `Answer:\n${list(playbook.answer)}`,
    `Completion (check the draft against each line; if one fails, go back to the step that fixes it, never forward):\n${list(playbook.completion ?? [], false)}`,
    `Commands the person may use: ${(playbook.commands ?? []).map(c => `"${c.name}" (${c.description})`).join('; ')}.`].join('\n');
}
