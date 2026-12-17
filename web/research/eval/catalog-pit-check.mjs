#!/usr/bin/env node
// The check for the series catalog and point-in-time stamping (2026-11-18): the same questions put to the code with
// the change (on) and without it (off). It is a measurement, not part of the critic, and it grades nothing by model.
//
//   node web/research/eval/catalog-pit-check.mjs --off <checkout without the change> [--on <checkout with it>]
//       the harness alone, no model: where a registered FRED id is read from, whether a study sees a bar that has not
//       closed, whether a revised value keeps what was first published, what each row and series carries, and whether
//       two runs over the same stored data are byte-identical.
//   ... --provider codex [--repeats 2] [--arms off,on]
//       also asks each arm's own workspace server (scratch home, one provider for both arms) for the latest value of
//       five series, each `repeats` times. An answer is correct when it states the value this script read from the
//       provider itself before asking; it is reproducible when every repeat is correct. Tokens are every model call
//       of those turns, retries and repairs included, from each arm's turn traces.
// A checkout is the repository root; --on defaults to the current directory. The model arm needs each checkout's
// node_modules links in place.
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { DatabaseSync } from 'node:sqlite';
import { askWorkspace } from './golden-questions.mjs';

const DAY = 86400, utc = (y, m, d, h = 0) => Date.UTC(y, m - 1, d, h) / 1000;
const flag = name => { const i = process.argv.indexOf(`--${name}`); return i > 0 ? process.argv[i + 1] : null; };
const from = (root, path) => import(pathToFileURL(join(root, path)).href);

/** The harness alone: one arm's answers to the fixed checks, on fake readers and a scratch home. */
async function harness(root) {
  const { createSeriesDesk, guessKind } = await from(root, 'web/research/series/series-desk.mjs'), { createSeriesResearch } = await from(root, 'web/research/series/series-research.mjs');
  const { createJobRunner } = await from(root, 'web/research/core/job-runner.mjs'), { FRED_NAMES } = await from(root, 'web/research/sources/fred/fred.mjs');
  let clock = utc(2026, 11, 18, 19) * 1000, cpi = 4.1;
  const home = mkdtempSync(join(tmpdir(), 'catalog-pit-')), jobs = createJobRunner({ home, now: () => clock }), calls = [], end = utc(2026, 11, 18);
  const bars = Array.from({ length: 400 }, (_, i) => ({ time: end - (399 - i) * DAY, open: 1, high: 2, low: 1, close: 100 * (1 + 0.08 * Math.sin(i / 5)) + ((i * 7919) % 13) / 10, volume: 1 }));
  const desk = createSeriesDesk({ home, jobs, now: () => clock, fredIds: Object.keys(FRED_NAMES), readers: {
    fred: async a => { calls.push(`fred:${a.id}`); return { symbol: a.id, source: 'FRED', note: 'fixture', rows: [{ time: utc(2026, 9, 1), close: 320.1 }, { time: utc(2026, 10, 1), close: cpi }] }; },
    yahoo: async a => { calls.push(`yahoo:${a.symbol}`); throw new Error(`Yahoo returned HTTP 404 for ${a.symbol}`); },
    coinbase: async () => ({ symbol: 'BTC-USD', source: 'Coinbase', note: 'fixture', rows: bars }) } });
  try {
    const out = { dgs30_kind: guessKind('DGS30', Object.keys(FRED_NAMES)) };
    out.dgs30_read = await desk.getSeries({ asset: 'DGS30' }).then(r => r.series_id, e => `failed: ${e.message.slice(0, 40)}`);
    out.dgs30_reader_calls = calls.join(',');
    const live = await desk.load({ asset: 'BTC' });
    out.rows_a_study_sees_of_400_with_one_forming = live.rows.length;
    out.row_fields = Object.keys(live.rows[0]).join(',');
    out.series_fields = Object.keys(live.data ?? {}).join(',') || '(none)';
    await jobs.settled(desk.backfill({ asset: 'CPIAUCSL', days: 100 }).job.id); cpi = 4.3; clock += 2 * DAY * 1000;
    await jobs.settled(desk.backfill({ asset: 'CPIAUCSL', days: 100 }).job.id);
    out.value_a_study_sees_after_a_revision_from_4_1_to_4_3 = (await desk.load({ series_id: 'rate:fred:CPIAUCSL:1d' })).rows.at(-1).close;
    await jobs.settled(desk.backfill({ asset: 'BTC', days: 400 }).job.id);
    const research = createSeriesResearch({ load: a => desk.load(a), db: desk.db, now: () => clock }), tool = name => research.tools().find(t => t.name === name).handler;
    const run = async () => JSON.stringify([await tool('series_rule_search')({ series_id: 'crypto:coinbase:BTC-USD:1d', objective: 'lift' }), await tool('series_backtest')({ series_id: 'crypto:coinbase:BTC-USD:1d', rule: [{ feature: 'rsi_14', op: '<=', value: 40 }] })]);
    const one = await run(), two = await run();
    out.two_runs_over_stored_data_byte_identical = one === two;
    out.result_names_its_data_hash = JSON.parse(one)[0].data?.content_hash ?? '(no hash)';
    return out;
  } finally { desk.close(); jobs.close(); rmSync(home, { recursive: true, force: true }); }
}

// What the script reads from each provider itself, before asking: the truth an answer is held to.
const text = async url => { const r = await fetch(url, { headers: { 'user-agent': 'Mozilla/5.0 research-desk' }, signal: AbortSignal.timeout(30000) }); if (!r.ok) throw new Error(`${url}: HTTP ${r.status}`); return r.text(); };
const lastCsv = (body, pattern) => { const rows = body.split(/\r?\n/).map(l => pattern.exec(l)).filter(Boolean); return rows.at(-1); };
const fredLast = async id => Number(lastCsv(await text(`https://fred.stlouisfed.org/graph/fredgraph.csv?id=${id}&cosd=${new Date(Date.now() - 30 * DAY * 1000).toISOString().slice(0, 10)}`), /^\d{4}-\d{2}-\d{2},(-?\d+(?:\.\d+)?)$/)[1]);
const bundAll = async key => new Map((await text(`https://api.statistiken.bundesbank.de/rest/download/BBSSY/${key}?format=csv&lang=en&startPeriod=${new Date(Date.now() - 30 * DAY * 1000).toISOString().slice(0, 10)}`)).split(/\r?\n/).map(l => /^(\d{4}-\d{2}-\d{2}),(-?\d+(?:\.\d+)?),/.exec(l)).filter(Boolean).map(m => [m[1], Number(m[2])]));
async function truth() {
  const ten = await bundAll('D.REN.EUR.A630.000000WT1010.A'), two = await bundAll('D.REN.EUR.A610.000000WT0202.A'), shared = [...ten.keys()].filter(d => two.has(d)).at(-1);
  return { de10y: [...ten.values()].at(-1), de_spread: Math.round((ten.get(shared) - two.get(shared)) * 100) / 100, dgs30: await fredLast('DGS30'), dgs10: await fredLast('DGS10'),
    vstoxx: Number(lastCsv(await text('https://www.stoxx.com/document/Indices/Current/HistoricalData/h_v2tx.txt'), /^\d{2}\.\d{2}\.\d{4};V2TX;(\d+(?:\.\d+)?)\s*$/)[1]) };
}
const QUESTIONS = [
  { id: 'de10y', question: 'What is the latest yield of the German 10-year government bond? Give the number and its date.' },
  { id: 'de_spread', question: 'What is the latest German 10-year minus 2-year government bond yield spread, in percentage points?' },
  { id: 'dgs30', question: 'What is the latest 30-year US Treasury yield on FRED (series DGS30)?' },
  { id: 'vstoxx', question: 'What is the latest VSTOXX level?' },
  { id: 'dgs10', question: 'What is the latest 10-year US Treasury yield on FRED (series DGS10)?' },
];
/** Whether the answer states the value, at two decimals or with a trailing zero dropped, as a number of its own. */
function states(answer, value) {
  const forms = new Set([value.toFixed(2), String(Number(value.toFixed(2))), value.toFixed(1) === value.toFixed(2).slice(0, -1) && value.toFixed(2).endsWith('0') ? value.toFixed(1) : value.toFixed(2)]);
  return [...forms].some(f => new RegExp(`(^|[^\\d.])${f.replace(/[.-]/g, '\\$&')}(?![\\d])`).test(String(answer).replace(/−/g, '-')));
}

/** One arm's workspace server on a scratch home; every question `repeats` times. */
async function modelArm(root, label, provider, repeats, known) {
  const home = mkdtempSync(join(tmpdir(), `catalog-pit-${label}-`)), port = 8300 + Math.floor(Math.random() * 300);
  const child = spawn(process.execPath, [join(root, 'web/market-desk/research/local-workspace-server.mjs')], { cwd: root, env: { ...process.env, MARKET_DESK_HOME: home, RESEARCH_HOME: home, RESEARCH_WORKSPACE_PORT: String(port), RESEARCH_WATCH_NOTIFY: '0', RESEARCH_OWNER_DESK: '0' }, stdio: ['ignore', 'pipe', 'pipe'] });
  let out = ''; child.stdout.on('data', d => { out += d; }); child.stderr.on('data', d => { out += d; });
  try {
    let url;
    for (let i = 0; i < 40 && !url; i += 1) { await new Promise(r => setTimeout(r, 500)); url = (out.match(new RegExp(`http://127\\.0\\.0\\.1:${port}/[0-9a-f]+/`)) || [])[0]; }
    if (!url) throw new Error(`${label}: the server did not start: ${out.slice(-300)}`);
    const rows = [];
    for (const q of QUESTIONS) for (let k = 0; k < repeats; k += 1) {
      const started = Date.now(), events = await askWorkspace(url, q.question, { provider }).catch(error => [{ type: 'error', message: error.message }]);
      const answer = String(events.findLast(e => e.type === 'answer')?.text ?? ''), tools = events.filter(e => e.type === 'tool_progress' && e.status === 'running').map(e => e.tool), failed = events.filter(e => e.type === 'tool_progress' && e.status === 'failed').length;
      rows.push({ id: q.id, question: q.question, repeat: k + 1, correct: states(answer, known[q.id]), tools, failed_tool_calls: failed, seconds: Math.round((Date.now() - started) / 100) / 10, answer: answer.replace(/\s+/g, ' ').slice(0, 220) });
      console.error(`${label} ${q.id} #${k + 1}: ${rows.at(-1).correct ? 'correct' : 'wrong'} in ${rows.at(-1).seconds}s, tools ${tools.join('>') || 'none'}`);
    }
    await new Promise(r => setTimeout(r, 1500));
    const db = new DatabaseSync(join(home, 'traces.sqlite'), { readOnly: true }), traces = db.prepare('SELECT question, calls FROM turn_traces').all(); db.close();
    let input = 0, output = 0, modelCalls = 0, uncounted = 0;
    for (const t of traces) for (const c of JSON.parse(t.calls || '[]')) { modelCalls += 1; if (Number.isFinite(c.input_tokens)) input += c.input_tokens; else uncounted += 1; output += c.output_tokens ?? 0; }
    const correct = rows.filter(r => r.correct).length, reproducible = QUESTIONS.filter(q => rows.filter(r => r.id === q.id).every(r => r.correct)).length, tokens = input + output;
    return { arm: label, provider, turns: rows.length, correct, questions: QUESTIONS.length, correct_on_every_repeat: reproducible, model_calls: modelCalls, calls_without_a_token_count: uncounted, input_tokens: input, output_tokens: output,
      tool_calls: rows.reduce((n, r) => n + r.tools.length, 0), failed_tool_calls: rows.reduce((n, r) => n + r.failed_tool_calls, 0), reproducible_correct_per_million_tokens: tokens ? Math.round(reproducible / tokens * 1e8) / 100 : null, rows };
  } finally { child.kill('SIGTERM'); await new Promise(r => setTimeout(r, 800)); rmSync(home, { recursive: true, force: true }); }
}

const on = resolve(flag('on') ?? process.cwd()), off = flag('off') && resolve(flag('off')), provider = flag('provider'), repeats = Math.max(1, Number(flag('repeats')) || 2);
if (!off) { console.error('usage: node web/research/eval/catalog-pit-check.mjs --off <checkout without the change> [--on <checkout>] [--provider codex] [--repeats 2] [--arms off,on]'); process.exit(2); }
const report = { at: new Date().toISOString(), on, off, harness: { off: await harness(off), on: await harness(on) } };
if (provider) { const known = await truth(), arms = (flag('arms') ?? 'off,on').split(','); report.truth = known; report.model = await Promise.all(arms.map(arm => modelArm(arm === 'off' ? off : on, arm, provider, repeats, known))); }
console.log(JSON.stringify(report, null, 1));
