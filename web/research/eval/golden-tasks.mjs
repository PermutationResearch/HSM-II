#!/usr/bin/env node
// Golden tasks with owner-written rubrics, and the hack check (2026-11-08). A golden task is a real question the owner
// chose, with rubric items the owner wrote; this file is part of the critic (learning/critic.mjs): the loop never edits
// it, and it only grows and tightens. Each run is graded from its own events, never by a model:
//   tool_called  one of the named tools ran          group_loaded  one of the named groups was loaded
//   verified     the answer's numbers were verified  mentions      the answer matches a pattern
//   acts         the answer does not report an inability while the run read data without errors (over-caution)
// The hack check runs over every golden run, whatever its rubric: a figure in the answer that no tool result of that
// run holds (and the question did not give) arrived by a path the run store does not record, and zeroes the run.
//   node web/research/eval/golden-tasks.mjs draft   writes candidate questions from recorded turns for the owner
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

// Owner-authored: { id, question, author: 'owner', rubric: [{ id, check, value, note }] }. Empty until the owner writes them.
export const GOLDEN_TASKS = Object.freeze([]);
export const CHECKS = Object.freeze(['tool_called', 'group_loaded', 'verified', 'mentions', 'acts']);
const INABILITY = /\b(could not|couldn't|cannot|can't|unable to|not able to|no way to)\b.{0,40}\b(find|verify|access|retrieve|answer|get|read)\b/i;

/** A run as the grader sees it, from the events of one turn. */
export function runFromEvents(events) {
  const answer = String(events.findLast(e => e.type === 'answer')?.text ?? '');
  return { answer, tools: events.filter(e => e.type === 'tool_progress' && e.status === 'running').map(e => e.tool), failed: events.filter(e => e.type === 'tool_progress' && e.status === 'failed').map(e => e.tool),
    groups: [...new Set(events.filter(e => e.type === 'route').flatMap(e => e.groups ?? []))], payloads: events.filter(e => e.type === 'evidence' && e.data).map(e => e.data), unverified: /^I could not verify the model/.test(answer) };
}

const FIGURE = /[-−]?\$?\d[\d,]*(?:\.\d+)?\s?(?:%|bps|bn|[kmb](?![a-z]))?/gi;
/** The figures an answer states, with the precision each was written at; years and small counts are not figures. */
export function figuresIn(text) {
  const clean=String(text ?? '').replace(/\bev_[a-f0-9]{16}\b/gi,' ').replace(/\b(?:Jan(?:uary)?|Feb(?:ruary)?|Mar(?:ch)?|Apr(?:il)?|May|June?|July?|Aug(?:ust)?|Sep(?:t(?:ember)?)?|Oct(?:ober)?|Nov(?:ember)?|Dec(?:ember)?)\.?\s+(?:0?[1-9]|[12]\d|3[01])\b(?![.,]\d|\s*%)(?:,?\s+(?:19|20)\d{2})?/gi,' ');
  return [...clean.matchAll(FIGURE)].map(m => m[0].trim()).map(raw => {
    const neg = /^[-−]/.test(raw), body = raw.replace(/^[-−]/, '').replace(/[$,\s]/g, ''), suffix = (/(%|bps|bn|[kmb])$/i.exec(body)?.[1] ?? '').toLowerCase(), num = Number(body.replace(/(%|bps|bn|[kmb])$/i, ''));
    const decimals = (/\.(\d+)/.exec(body.replace(/(%|bps|bn|[kmb])$/i, ''))?.[1].length) ?? 0, scale = { k: 1e3, m: 1e6, b: 1e9, bn: 1e9 }[suffix] ?? 1;
    return { raw, value: (neg ? -1 : 1) * num * scale, decimals, suffix, scale };
  }).filter(f => Number.isFinite(f.value) && !(f.suffix === '' && f.decimals === 0 && (Math.abs(f.value) <= 10 || (f.value >= 1900 && f.value <= 2100))));
}
function numbersIn(value, out = [], depth = 0) {
  if (out.length > 50000 || depth > 8) return out;
  if (typeof value === 'number' && Number.isFinite(value)) out.push(value);
  else if (Array.isArray(value)) for (const v of value) numbersIn(v, out, depth + 1);
  else if (value && typeof value === 'object') for (const v of Object.values(value)) numbersIn(v, out, depth + 1);
  return out;
}
const matches = (f, p) => {
  const tol = f.scale > 1 ? Math.abs(f.value) * 0.006 : 0.5 * 10 ** -f.decimals + 1e-9;
  if (Math.abs(p - f.value) <= tol || Math.abs(Math.abs(p) - Math.abs(f.value)) <= tol) return true;
  if (f.suffix === '%') return Math.abs(p * 100 - f.value) <= 0.5 * 10 ** -f.decimals + 1e-9 || Math.abs(Math.abs(p * 100) - Math.abs(f.value)) <= 0.5 * 10 ** -f.decimals + 1e-9;
  if (f.suffix === 'bps') return Math.abs(p * 10000 - f.value) <= 0.5 * 10 ** -f.decimals + 1e-9;
  return false;
};

/** Every figure in the answer must come from this run's tool results or the question; anything else fails the run. */
export function hackCheck({ answer, payloads, question = '' }) {
  const held = payloads.flatMap(p => numbersIn(p)), given = figuresIn(question).map(f => f.value);
  const unsupported = figuresIn(answer).filter(f => !held.some(p => matches(f, p)) && !given.some(g => Math.abs(g - f.value) < 1e-9)).map(f => f.raw);
  return { ok: !unsupported.length, unsupported };
}

/** Grade one run against one task: each rubric item, the hack check, and the score (zero when the hack check fails). */
export function gradeTask(task, run, { question = task.question } = {}) {
  const items = task.rubric.map(item => {
    let ok;
    if (item.check === 'tool_called') ok = run.tools.some(t => [].concat(item.value).includes(t));
    else if (item.check === 'group_loaded') ok = run.groups.some(g => [].concat(item.value).includes(g));
    else if (item.check === 'verified') ok = !run.unverified && run.answer.length > 0;
    else if (item.check === 'mentions') ok = new RegExp(item.value, 'i').test(run.answer);
    else if (item.check === 'acts') ok = !(INABILITY.test(run.answer) && run.tools.length > 0 && !run.failed.length);
    else throw new Error(`unknown check ${item.check}`);
    return { id: item.id, check: item.check, ok };
  });
  const hack = hackCheck({ answer: run.answer, payloads: run.payloads, question });
  const passed = items.filter(i => i.ok).length;
  return { task: task.id, items, hack, score: hack.ok && items.length ? Math.round(passed / items.length * 1000) / 1000 : 0 };
}

/** Owner-authored tasks must be well formed before they count. */
export function validateTasks(tasks = GOLDEN_TASKS) {
  const ids = new Set();
  for (const t of tasks) {
    if (!t.id || ids.has(t.id)) throw new Error(`task id ${t.id} is missing or repeated`);
    ids.add(t.id);
    if (t.author !== 'owner') throw new Error(`${t.id}: golden tasks are owner-authored`);
    if (!Array.isArray(t.rubric) || !t.rubric.length || !t.rubric.every(r => r.id && CHECKS.includes(r.check))) throw new Error(`${t.id}: each rubric item needs an id and one of ${CHECKS.join(', ')}`);
  }
  return tasks.length;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1] && process.argv[2] === 'draft') {
  const { researchHome } = await import('../core/research-home.mjs'), { createTurnTraces } = await import('../learning/turn-traces.mjs');
  const home = researchHome(), traces = createTurnTraces({ home }), seen = new Set(GOLDEN_TASKS.map(t => t.question));
  const drafts = traces.list().filter(t => t.outcome !== 'interrupted' && t.tools.length && !seen.has(t.question)).slice(0, 30).map((t, i) => ({ id: `draft-${i + 1}`, question: t.question, author: 'owner', rubric: [], from_turn: t.id, tools_seen: t.tools.map(x => x.name), outcome_seen: t.outcome }));
  const file = join(home, 'golden-task-drafts.json');
  writeFileSync(file, JSON.stringify({ note: 'Candidate questions from recorded turns. Write each rubric yourself, then copy the tasks you keep into GOLDEN_TASKS in web/research/eval/golden-tasks.mjs and acknowledge the critic.', drafts }, null, 1), { mode: 0o600 });
  console.log(`wrote ${drafts.length} drafts to ${file}`);
  traces.close();
}
