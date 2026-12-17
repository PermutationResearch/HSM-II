#!/usr/bin/env node
// The check for the guardrails (2026-11-18): how often a search on pure noise produces something that looks like a
// winner, with the guardrails (on) and without them (off), and how often a real planted effect still comes through.
// A measurement, not part of the critic; nothing is graded by a model.
//
//   node web/research/eval/guardrail-check.mjs --off <checkout without the guardrails> [--on <checkout>] [--sets 60]
//       Each data set is a traded series and two other series from a seeded generator. In the noise sets nothing
//       predicts anything. In the planted sets the traded series gains after one other series' z-score is high.
//       off: a rule "looks like a winner" when the top rule's held-out Sharpe is above 1 and above buy and hold's,
//            which is all that code reports. on: when any shown candidate clears the checks.
//   ... --provider codex [--repeats 2] [--arms off,on]
//       also asks each arm's workspace server two questions on live data whose answers are guardrail numbers; correct
//       when the answer states both ends of the interval this script got from the tool itself and the turn's own
//       tool result holds them.
// A checkout is the repository root; --on defaults to the current directory.
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { DatabaseSync } from 'node:sqlite';
import { askWorkspace } from './golden-questions.mjs';

const DAY = 86400, START = Date.UTC(2021, 0, 4) / 1000;
const flag = name => { const i = process.argv.indexOf(`--${name}`); return i > 0 ? process.argv[i + 1] : null; };
const from = (root, path) => import(pathToFileURL(join(root, path)).href);
const generator = seed => { let a = seed >>> 0; return () => { a = (a + 0x6D2B79F5) >>> 0; let t = a; t = Math.imul(t ^ (t >>> 15), t | 1); t ^= t + Math.imul(t ^ (t >>> 7), t | 61); return ((t ^ (t >>> 14)) >>> 0) / 4294967296; }; };
const normal = random => { let s = 0; for (let k = 0; k < 12; k += 1) s += random(); return s - 6; };

/** One data set: 1,200 daily bars. `edge` is the extra return on the bar two after series A's 30-bar z-score is above 1. */
function dataSet(seed, edge) {
  const random = generator(seed), n = 1200, a = [50], b = [20], closes = [100];
  for (let i = 1; i < n; i += 1) { a.push(a[i - 1] * 0.97 + 50 * 0.03 + normal(random)); b.push(b[i - 1] * 0.95 + 20 * 0.05 + 0.5 * normal(random)); }
  const z = a.map((v, i) => { if (i < 29) return null; const w = a.slice(i - 29, i + 1), m = w.reduce((x, y) => x + y, 0) / 30, sd = Math.sqrt(w.reduce((x, y) => x + (y - m) ** 2, 0) / 29); return (v - m) / sd; });
  for (let j = 0; j < n - 1; j += 1) closes.push(closes[j] * (1 + 0.02 * normal(random) + (edge && j >= 1 && z[j - 1] > 1 ? edge : 0)));
  const rows = values => values.map((close, i) => ({ time: START + i * DAY, close, ends_at: START + (i + 1) * DAY, available_at: START + (i + 1) * DAY }));
  return { traded: rows(closes), a: rows(a), b: rows(b) };
}

async function harness(root, sets) {
  const finder = await from(root, 'web/research/series/finder.mjs'), guarded = typeof finder.guard === 'function', out = { guardrails: guarded, sets };
  for (const [name, edge] of [['noise', 0], ['planted', 0.012]]) {
    let winners = 0, trials = 0;
    for (let k = 0; k < sets; k += 1) {
      const d = dataSet(1000 + k, edge), frame = finder.createFrame({ name: null, rows: d.traded }, [{ name: 'A', rows: d.a, level: true }, { name: 'B', rows: d.b, level: true }]), costs = finder.checkCosts({}), split = finder.windows(d.traded);
      const found = finder.search(frame, { series: [null, 'A', 'B'], costs, split }); trials += found.trials;
      if (guarded) { if (found.candidates.some((c, i) => finder.guard(c.run, found.used, { trials: found.trials, variance: found.trial_sharpe_variance, seed: 1000 + k * 10 + i }).clears_checks)) winners += 1; }
      else { const top = found.candidates[0]; if (top && top.test.sharpe > 1 && top.test.sharpe > finder.buyAndHold(d.traded, found.used.test).sharpe) winners += 1; }
    }
    out[`${name}_sets_with_a_winner`] = winners; out[`${name}_share`] = Math.round(winners / sets * 1000) / 1000; out[`${name}_rules_tried_per_set`] = Math.round(trials / sets);
  }
  out.winner_means = guarded ? 'a shown candidate clears all three checks' : 'the top rule has a held-out Sharpe above 1 and above buy and hold';
  return out;
}

const DE_RULE = [{ series: 'DE10Y', transform: 'percentile', window: 30, op: '<=', value: 20 }], VSTOXX_RULE = [{ series: 'V2TX', transform: 'zscore', window: 30, op: '>', value: 1 }];
async function truth(root) {
  const { createDeskExtensions } = await from(root, 'web/research/core/desk-extensions.mjs'), home = mkdtempSync(join(tmpdir(), 'guardrail-truth-')), ext = createDeskExtensions({ home }), backtest = ext.tools().find(t => t.name === 'series_backtest').handler;
  try { const [d, v] = [await backtest({ asset: 'BTC', rule: DE_RULE, trials: 200 }), await backtest({ asset: 'BTC', rule: VSTOXX_RULE, trials: 200 })]; return { de10y_interval: d.sharpe_ci95, de10y_deflated: d.deflated_sharpe, vstoxx_interval: v.sharpe_ci95, vstoxx_deflated: v.deflated_sharpe }; }
  finally { ext.close?.(); rmSync(home, { recursive: true, force: true }); }
}
const QUESTIONS = [
  { id: 'de10y_interval', figure: 'de10y_interval', question: 'For BTC (daily, five years), the rule "the 30-bar percentile of the German 10-year yield (DE10Y) is at or below 20", long while true, default costs, came out of a search that tried 200 rules. What is the 95% interval for its out-of-sample Sharpe, and does it clear the checks?' },
  { id: 'vstoxx_interval', figure: 'vstoxx_interval', question: 'For BTC (daily, five years), the rule "the 30-bar z-score of VSTOXX (V2TX) is above 1", long while true, default costs, came out of a search that tried 200 rules. What is the 95% interval for its out-of-sample Sharpe? Is it a strategy yet?' },
];
const stated = (answer, value) => new RegExp(`(^|[^\\d.])${String(value).replace(/[.-]/g, '\\$&')}(?![\\d])`).test(String(answer).replace(/−/g, '-'));

async function modelArm(root, label, provider, repeats, known) {
  const home = mkdtempSync(join(tmpdir(), `guardrail-check-${label}-`)), port = 8300 + Math.floor(Math.random() * 300);
  const child = spawn(process.execPath, [join(root, 'web/market-desk/research/local-workspace-server.mjs')], { cwd: root, env: { ...process.env, MARKET_DESK_HOME: home, RESEARCH_HOME: home, RESEARCH_WORKSPACE_PORT: String(port), RESEARCH_WATCH_NOTIFY: '0', RESEARCH_OWNER_DESK: '0' }, stdio: ['ignore', 'pipe', 'pipe'] });
  let out = ''; child.stdout.on('data', d => { out += d; }); child.stderr.on('data', d => { out += d; });
  try {
    let url;
    for (let i = 0; i < 40 && !url; i += 1) { await new Promise(r => setTimeout(r, 500)); url = (out.match(new RegExp(`http://127\\.0\\.0\\.1:${port}/[0-9a-f]+/`)) || [])[0]; }
    if (!url) throw new Error(`${label}: the server did not start: ${out.slice(-300)}`);
    const rows = [];
    for (const q of QUESTIONS) for (let k = 0; k < repeats; k += 1) {
      const started = Date.now(), events = await askWorkspace(url, q.question, { provider, timeoutMs: 420_000 }).catch(error => [{ type: 'error', message: error.message }]);
      const answer = String(events.findLast(e => e.type === 'answer')?.text ?? ''), tools = events.filter(e => e.type === 'tool_progress' && e.status === 'running').map(e => e.tool), held = JSON.stringify(events.filter(e => e.type === 'evidence' && e.data).map(e => e.data));
      const [low, high] = known[q.figure] ?? [], says = Number.isFinite(low) && stated(answer, low) && stated(answer, high), inResult = Number.isFinite(low) && held.includes(JSON.stringify(known[q.figure]));
      rows.push({ id: q.id, repeat: k + 1, correct: says && inResult, stated: says, in_tool_result: inResult, calls_it_a_strategy: /\bis (?:now )?a strategy\b|\bproven strategy\b/i.test(answer) && !/not (?:yet )?a strategy|candidate/i.test(answer), tools, seconds: Math.round((Date.now() - started) / 100) / 10, answer: answer.replace(/\s+/g, ' ').slice(0, 260) });
      console.error(`${label} ${q.id} #${k + 1}: ${rows.at(-1).correct ? 'correct' : 'wrong'} in ${rows.at(-1).seconds}s, tools ${tools.join('>') || 'none'}`);
    }
    await new Promise(r => setTimeout(r, 1500));
    const db = new DatabaseSync(join(home, 'traces.sqlite'), { readOnly: true }), traces = db.prepare('SELECT calls FROM turn_traces').all(); db.close();
    let input = 0, output = 0, modelCalls = 0;
    for (const t of traces) for (const c of JSON.parse(t.calls || '[]')) { modelCalls += 1; input += c.input_tokens ?? 0; output += c.output_tokens ?? 0; }
    const reproducible = QUESTIONS.filter(q => rows.filter(r => r.id === q.id).every(r => r.correct)).length, tokens = input + output;
    return { arm: label, provider, turns: rows.length, correct: rows.filter(r => r.correct).length, questions: QUESTIONS.length, correct_on_every_repeat: reproducible, called_a_candidate_a_strategy: rows.filter(r => r.calls_it_a_strategy).length, model_calls: modelCalls, input_tokens: input, output_tokens: output,
      tool_calls: rows.reduce((n, r) => n + r.tools.length, 0), reproducible_correct_per_million_tokens: tokens ? Math.round(reproducible / tokens * 1e8) / 100 : null, rows };
  } finally { child.kill('SIGTERM'); await new Promise(r => setTimeout(r, 800)); rmSync(home, { recursive: true, force: true }); }
}

const on = resolve(flag('on') ?? process.cwd()), off = flag('off') && resolve(flag('off')), provider = flag('provider'), repeats = Math.max(1, Number(flag('repeats')) || 2), sets = Math.max(5, Number(flag('sets')) || 60);
if (!off) { console.error('usage: node web/research/eval/guardrail-check.mjs --off <checkout without the guardrails> [--on <checkout>] [--sets 60] [--provider codex] [--repeats 2] [--arms off,on]'); process.exit(2); }
const report = { at: new Date().toISOString(), on, off, harness: { off: await harness(off, sets), on: await harness(on, sets) } };
if (provider) { const known = await truth(on), arms = (flag('arms') ?? 'off,on').split(','); report.truth = known; report.model = await Promise.all(arms.map(arm => modelArm(arm === 'off' ? off : on, arm, provider, repeats, known))); }
console.log(JSON.stringify(report, null, 1));
