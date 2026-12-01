#!/usr/bin/env node
// The check for the candidate finder (2026-11-18): the same requests put to the code with the finder (on) and
// without it (off). A measurement, not part of the critic; nothing is graded by a model.
//
//   node web/research/eval/finder-check.mjs --off <checkout without the finder> [--on <checkout with it>]
//       the harness alone on a fixture: whether a search can use another series, whether two runs over the same rows
//       are byte-identical, and how large the result is.
//   ... --provider codex [--repeats 2] [--arms off,on]
//       also asks each arm's own workspace server three questions, each `repeats` times. Two need the finder (a rule
//       on another series, with its held-out Sharpe); one is a feature backtest both arms can do. An answer is
//       correct when it states the figure this script computed from the same live data with the tool itself, and
//       the turn's own tool result holds that figure. Tokens are every model call of those turns, from each arm's
//       turn traces.
// A checkout is the repository root; --on defaults to the current directory.
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { DatabaseSync } from 'node:sqlite';
import { askWorkspace } from './golden-questions.mjs';

const DAY = 86400, START = Date.UTC(2023, 0, 2) / 1000;
const flag = name => { const i = process.argv.indexOf(`--${name}`); return i > 0 ? process.argv[i + 1] : null; };
const from = (root, path) => import(pathToFileURL(join(root, path)).href);
const noise = i => ((i * 7919 + 13) % 101) / 101 - 0.5;

/** The harness alone: a traded series that follows another series' z-score by two bars, searched by each arm. */
async function harness(root) {
  const { createSeriesResearch } = await from(root, 'web/research/series/series-research.mjs');
  const home = mkdtempSync(join(tmpdir(), 'finder-check-')), db = new DatabaseSync(join(home, 'h.sqlite'));
  const signal = Array.from({ length: 700 }, (_, i) => 50 + 8 * Math.sin(i / 9) + 6 * noise(i * 3)), closes = [100];
  const z = signal.map((v, i) => { if (i < 19) return null; const w = signal.slice(i - 19, i + 1), m = w.reduce((a, b) => a + b, 0) / 20, sd = Math.sqrt(w.reduce((a, x) => a + (x - m) ** 2, 0) / 19); return (v - m) / sd; });
  for (let j = 0; j < 699; j += 1) closes.push(closes[j] * (1 + (j >= 1 && z[j - 1] > 1 ? 0.012 : 0.004 * noise(j * 5) - 0.001)));
  const rows = values => values.map((close, i) => ({ time: START + i * DAY, close, ends_at: START + (i + 1) * DAY, available_at: START + (i + 1) * DAY }));
  const data = id => ({ series_id: id, source: 'fixture', units: 'USD', as_of: 1, rows: 700, content_hash: id.length.toString(16).padStart(64, '0'), publication: {}, revision: { behavior: 'final' }, point_in_time: { status: 'yes', note: '' } });
  const load = async a => (a.asset === 'SIG' ? { series_id: 'rate:fixture:SIG:1d', kind: 'rate', symbol: 'SIG', interval: '1d', source: 'fixture', rows: rows(signal), data: data('rate:fixture:SIG:1d') } : { series_id: 'crypto:fixture:BTC-USD:1d', kind: 'crypto', symbol: 'BTC-USD', interval: '1d', source: 'fixture', rows: rows(closes), data: data('crypto:fixture:BTC-USD:1d') });
  try {
    let clock = (START + 800 * DAY) * 1000;
    const research = createSeriesResearch({ load, db, now: () => clock }), search = research.tools().find(t => t.name === 'series_rule_search'), args = { asset: 'BTC', signals: ['SIG'], transforms: ['zscore', 'percentile'], window: 20 };
    const accepts = 'signals' in search.inputSchema.properties, out = { search_accepts_another_series: accepts };
    if (!accepts) { const r = await search.handler({ asset: 'BTC' }); out.what_it_ranks_on = 'train hit-rate lift'; out.top_rule = r.rules[0]?.text ?? null; out.reports_sharpe = false; return out; }
    const one = await search.handler(args); clock += 90_000; const two = await search.handler(args);
    out.two_runs_a_minute_apart_byte_identical = JSON.stringify(one) === JSON.stringify(two);
    out.result_bytes = JSON.stringify(one).length; out.rules_tried = one.trials; out.top_rule = one.rules[0].text; out.top_train_sharpe = one.rules[0].train.sharpe; out.top_test_sharpe = one.rules[0].holdout.sharpe; out.buy_hold_test_sharpe = one.buy_hold.holdout.sharpe; out.candidate_id = one.rules[0].id; out.label = one.label;
    return out;
  } finally { db.close(); rmSync(home, { recursive: true, force: true }); }
}

const VSTOXX_RULE = [{ series: 'V2TX', transform: 'zscore', window: 30, op: '>', value: 1 }], DE_RULE = [{ series: 'DE10Y', transform: 'percentile', window: 30, op: '<=', value: 20 }], RSI_RULE = [{ feature: 'rsi_14', op: '<=', value: 30 }];
/** What the tool itself answers on the live data right now: the figure each answer is held to. */
async function truth(root) {
  const { createDeskExtensions } = await from(root, 'web/research/core/desk-extensions.mjs'), home = mkdtempSync(join(tmpdir(), 'finder-truth-')), ext = createDeskExtensions({ home }), backtest = ext.tools().find(t => t.name === 'series_backtest').handler;
  try { const [v, d, r] = [await backtest({ asset: 'BTC', rule: VSTOXX_RULE }), await backtest({ asset: 'BTC', rule: DE_RULE }), await backtest({ asset: 'BTC', rule: RSI_RULE })];
    return { vstoxx_test_sharpe: v.kpis.holdout.sharpe, vstoxx_firing_today: v.firing_today, de10y_test_sharpe: d.kpis.holdout.sharpe, rsi_total_return_pct: r.total_return_pct }; }
  finally { ext.close?.(); rmSync(home, { recursive: true, force: true }); }
}
const QUESTIONS = [
  { id: 'vstoxx_rule', key: 'vstoxx_test_sharpe', question: 'For BTC (daily, five years), take the rule "the 30-bar z-score of VSTOXX (V2TX) is above 1": hold BTC long while it is true. What is its Sharpe on the held-out last 20% of bars with default costs, and is it firing today?' },
  { id: 'de10y_rule', key: 'de10y_test_sharpe', question: 'For BTC (daily, five years), backtest the rule "the 30-bar percentile of the German 10-year yield (DE10Y) is at or below 20", long while true, default costs. What is its Sharpe on the held-out last 20% of bars?' },
  { id: 'rsi_feature', key: 'rsi_total_return_pct', question: 'Backtest BTC (daily, five years) with the rule rsi_14 <= 30, long, hold 5 bars, 10 bp fees. What is the total return in percent?' },
];
const numbers = value => [value.toFixed(2), String(Number(value.toFixed(2))), value.toFixed(1) === value.toFixed(2).slice(0, -1) && value.toFixed(2).endsWith('0') ? value.toFixed(1) : value.toFixed(2)];
const states = (answer, value) => Number.isFinite(value) && numbers(value).some(f => new RegExp(`(^|[^\\d.])${f.replace(/[.-]/g, '\\$&')}(?![\\d])`).test(String(answer).replace(/−/g, '-')));

async function modelArm(root, label, provider, repeats, known) {
  const home = mkdtempSync(join(tmpdir(), `finder-check-${label}-`)), port = 8300 + Math.floor(Math.random() * 300);
  const child = spawn(process.execPath, [join(root, 'web/market-desk/research/local-workspace-server.mjs')], { cwd: root, env: { ...process.env, MARKET_DESK_HOME: home, RESEARCH_HOME: home, RESEARCH_WORKSPACE_PORT: String(port), RESEARCH_WATCH_NOTIFY: '0', RESEARCH_OWNER_DESK: '0' }, stdio: ['ignore', 'pipe', 'pipe'] });
  let out = ''; child.stdout.on('data', d => { out += d; }); child.stderr.on('data', d => { out += d; });
  try {
    let url;
    for (let i = 0; i < 40 && !url; i += 1) { await new Promise(r => setTimeout(r, 500)); url = (out.match(new RegExp(`http://127\\.0\\.0\\.1:${port}/[0-9a-f]+/`)) || [])[0]; }
    if (!url) throw new Error(`${label}: the server did not start: ${out.slice(-300)}`);
    const rows = [];
    for (const q of QUESTIONS) for (let k = 0; k < repeats; k += 1) {
      const started = Date.now(), events = await askWorkspace(url, q.question, { provider }).catch(error => [{ type: 'error', message: error.message }]);
      const answer = String(events.findLast(e => e.type === 'answer')?.text ?? ''), tools = events.filter(e => e.type === 'tool_progress' && e.status === 'running').map(e => e.tool), held = JSON.stringify(events.filter(e => e.type === 'evidence' && e.data).map(e => e.data));
      const value = known[q.key], inResult = Number.isFinite(value) && held.includes(String(value));
      rows.push({ id: q.id, repeat: k + 1, correct: states(answer, value) && inResult, stated: states(answer, value), in_tool_result: inResult, tools, seconds: Math.round((Date.now() - started) / 100) / 10, answer: answer.replace(/\s+/g, ' ').slice(0, 240) });
      console.error(`${label} ${q.id} #${k + 1}: ${rows.at(-1).correct ? 'correct' : 'wrong'} in ${rows.at(-1).seconds}s, tools ${tools.join('>') || 'none'}`);
    }
    await new Promise(r => setTimeout(r, 1500));
    const db = new DatabaseSync(join(home, 'traces.sqlite'), { readOnly: true }), traces = db.prepare('SELECT calls FROM turn_traces').all(); db.close();
    let input = 0, output = 0, modelCalls = 0;
    for (const t of traces) for (const c of JSON.parse(t.calls || '[]')) { modelCalls += 1; input += c.input_tokens ?? 0; output += c.output_tokens ?? 0; }
    const reproducible = QUESTIONS.filter(q => rows.filter(r => r.id === q.id).every(r => r.correct)).length, tokens = input + output;
    return { arm: label, provider, turns: rows.length, correct: rows.filter(r => r.correct).length, questions: QUESTIONS.length, correct_on_every_repeat: reproducible, model_calls: modelCalls, input_tokens: input, output_tokens: output, tool_calls: rows.reduce((n, r) => n + r.tools.length, 0),
      reproducible_correct_per_million_tokens: tokens ? Math.round(reproducible / tokens * 1e8) / 100 : null, rows };
  } finally { child.kill('SIGTERM'); await new Promise(r => setTimeout(r, 800)); rmSync(home, { recursive: true, force: true }); }
}

const on = resolve(flag('on') ?? process.cwd()), off = flag('off') && resolve(flag('off')), provider = flag('provider'), repeats = Math.max(1, Number(flag('repeats')) || 2);
if (!off) { console.error('usage: node web/research/eval/finder-check.mjs --off <checkout without the finder> [--on <checkout>] [--provider codex] [--repeats 2] [--arms off,on]'); process.exit(2); }
const report = { at: new Date().toISOString(), on, off, harness: { off: await harness(off), on: await harness(on) } };
if (provider) { const known = await truth(on), arms = (flag('arms') ?? 'off,on').split(','); report.truth = known; report.model = await Promise.all(arms.map(arm => modelArm(arm === 'off' ? off : on, arm, provider, repeats, known))); }
console.log(JSON.stringify(report, null, 1));
