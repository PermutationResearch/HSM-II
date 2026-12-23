#!/usr/bin/env node
// Product eval on pinned snapshots (owner, 2026-11-10). Scores Trenches, Pinechart and THELMA apart, each on a
// research_workspace snapshot pinned before the run, with expected figures the engine computed from that snapshot.
//   node scripts/research/product-eval.mjs draft [--home DIR] [--source <product>=<json>]…
//       Pins one snapshot per product in DIR's research.sqlite (the desk home by default) and writes candidate cases to
//       <home>/evals/product-case-drafts.json. Nothing is a case until the owner reviews it and copies it into
//       web/research/eval/product-cases.mjs (the critic); agents never write that file.
//   node scripts/research/product-eval.mjs run <workspace-url> [--provider claude|codex|…] [--repeat N] [--settle-ms N] [--home DIR]
//       Asks each owner-written case on a running workspace whose home is DIR (so its snapshots and turn traces are
//       there), joins the durable session journal for parent/child tokens and recorded retries, and writes per-product scorecards with
//       the range over repeats to <home>/evals/. Each turn is a new thread in that workspace: run it on a workspace
//       started with its own RESEARCH_HOME when the owner's threads must stay untouched.
//       Qualification fails if the observed main model, runtime or policy drifts, or its identity is missing.
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { randomUUID, createHash } from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';
import { deskHome, resolveStorePath } from '../../desk-home.mjs';
import { createResearchJobs } from '../../research-jobs.mjs';
import { researchTools } from '../../research-mcp.mjs';
import { PRODUCT_CASES } from '../../../research/eval/product-cases.mjs';
import { askWorkspace } from '../../../research/eval/golden-questions.mjs';
import { PRODUCTS, gradeProductRun, repeatReliability, repeatControls, validateProductCases } from '../../../research/learning/product-score.mjs';

import {settleSessionCost,withSessionCost,sessionCostScorecards as scorecards,sessionCostRanges as scorecardRanges,sessionCostControls} from '../../research/product-session-cost.mjs';

const argv = process.argv.slice(2), flag = name => { const i = argv.indexOf(name); return i >= 0 ? argv[i + 1] : undefined; };
const home = flag('--home') || deskHome();
const sources = Object.fromEntries(argv.flatMap((a, i) => (a === '--source' ? [argv[i + 1].split(/=(.*)/s).slice(0, 2)] : [])).map(([p, j]) => [p, JSON.parse(j)]));

function datasetPaths() {
  const env = process.env;
  return { trenches: env.MARKET_DESK_RESEARCH_STORE || resolveStorePath({ root: new URL('../..', import.meta.url).pathname }), pinechart: env.PINECHART_RESEARCH_STUDY || join(home, 'pinechart-research-study.json'),
    thelma: env.THELMA_RESEARCH_LEDGER || join(env.HOME, 'alloiq-replica/data/state/decision_ledger.json'), thelmaOutcomes: env.THELMA_RESEARCH_OUTCOMES || join(home, 'thelma-outcomes.json') };
}

async function draft() {
  const paths = datasetPaths(), jobs = createResearchJobs({ dbPath: join(home, 'research.sqlite'), storePath: paths.trenches });
  const workspace = researchTools(jobs, paths).find(t => t.name === 'research_workspace'), drafts = [], failed = [];
  const evaluated_at = Math.floor(Date.now() / 1000) - 60, day = new Date(evaluated_at * 1000).toISOString().slice(0, 10);
  for (const product of PRODUCTS) {
    try {
      const source = sources[product], call = (action, request, snapshot_id) => workspace.handler({ product, action, request_json: JSON.stringify({ ...(source ? { source } : {}), ...request }), ...(snapshot_id ? { snapshot_id } : {}) });
      const described = await call('features', {}), snapshot_id = described.snapshot.id;
      // THELMA declares no feature list (its factors live on each decision), so take the first row's facts.
      let features = (described.features || []).slice(0, 3).map(f => ({ id: f.id ?? f }));
      if (!features.length) {
        const { loadDataset } = await import('../../research/common-data.mjs'), rows = loadDataset(product, source, paths).rows;
        features = Object.keys(rows.find(r => r.facts && Object.keys(r.facts).length)?.facts ?? {}).slice(0, 3).map(id => ({ id }));
        if (!features.length) throw new Error(`its ${rows.length} rows carry no decision-time facts (${rows.filter(r => r.at == null).length} with no time), so there is nothing to score`);
      }
      const check = await call('check', { features, evaluated_at }, snapshot_id), c = check.coverage;
      // Small whole numbers and years are not figures to the grader (golden-tasks figuresIn), so they cannot be expected.
      const expected = [['observations', c.input, 'coverage.input'], ['outcome eligible', c.outcome_eligible, 'coverage.outcome_eligible'], ['pending outcomes', c.exclusion_reasons?.pending_outcome, 'coverage.exclusion_reasons.pending_outcome'], ['mean outcome', check.label_baseline?.mean, 'label_baseline.mean']]
        .filter(([, v]) => Number.isFinite(v) && !(Number.isInteger(v) && Math.abs(v) <= 10)).map(([label, value, path]) => ({ label, value, path }));
      if (!expected.length) throw new Error(`its coverage has no figure the grader can match (observations ${c.input}, outcome eligible ${c.outcome_eligible}); widen the source selection`);
      drafts.push({ id: `${product}-coverage-${day}`, product, snapshot_id, author: 'draft', question: `Using research_workspace snapshot ${snapshot_id} (${product}), evaluated at ${new Date(evaluated_at * 1000).toISOString()}: how many observations does it hold, how many had an outcome known by then, and what is the mean outcome? Use exactly these identity feature specs: ${JSON.stringify(features)}. Use unit ${check.outcome?.unit ?? 'unavailable'}: ${check.outcome?.description ?? 'outcome definition unavailable'}. This is coverage, not evidence of strategy alpha.`,
        expected, evaluated_at, features, outcome: check.outcome, mapping_sha256: described.snapshot.mapping_sha256, source_sha256: described.snapshot.source_sha256 });
    } catch (error) { failed.push({ product, error: error.message.slice(0, 300) }); }
  }
  const dir = join(home, 'evals'), file = join(dir, 'product-case-drafts.json');
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  writeFileSync(file, JSON.stringify({ at: new Date().toISOString(), note: 'Candidates only. Review each question and figure, then copy accepted cases into web/research/eval/product-cases.mjs.', drafts, failed }, null, 1), { mode: 0o600 });
  for (const d of drafts) console.log(`draft ${d.id}: snapshot ${d.snapshot_id.slice(0, 12)} · ${d.expected.map(x => `${x.label} ${x.value}`).join(' · ')}`);
  for (const f of failed) console.log(`no draft for ${f.product}: ${f.error}`);
  console.log(`drafts: ${file}`);
}

function traceFor(threadId) {
  let db;
  try { db = new DatabaseSync(join(home, 'traces.sqlite'), { readOnly: true }); const row = db.prepare('SELECT * FROM turn_traces WHERE thread_id=? ORDER BY started_at DESC LIMIT 1').get(threadId); return row ? { id: row.id, calls: JSON.parse(row.calls || '[]'), code: JSON.parse(row.code || 'null'), policy: JSON.parse(row.policy || 'null'), stop_reason: row.stop_reason ?? null, lifecycle: JSON.parse(row.lifecycle || 'null') } : null; }
  catch { return null; } finally { db?.close(); }
}

async function run() {
  const url = argv.find(a => /^https?:\/\//.test(a)), provider = flag('--provider') || 'claude', repeat = argv.includes('--repeat') ? Number(flag('--repeat')) : 1;
  if (!Number.isSafeInteger(repeat) || repeat < 1) throw new Error('--repeat must be a positive integer');
  const settleMs=argv.includes('--settle-ms')?Number(flag('--settle-ms')):60000;if(!Number.isSafeInteger(settleMs)||settleMs<0)throw Error('--settle-ms must be a nonnegative integer');
  if (!url) throw new Error('usage: product-eval.mjs run <workspace-url> [--provider P] [--repeat N] [--settle-ms N] [--home DIR]');
  const cases = PRODUCT_CASES;
  validateProductCases(cases);
  if (!cases.length) { console.log('No owner-written product cases yet: run `draft`, review the drafts, and copy accepted ones into web/research/eval/product-cases.mjs.'); process.exitCode = 2; return; }
  const { codeVersion } = await import('../../../research/learning/code-version.mjs'), { criticFingerprint } = await import('../../../research/learning/critic.mjs');
  const evaluatorCode=codeVersion(),evaluatorCritic=criticFingerprint().sha256;
  const repeats = [];
  for (let r = 1; r <= repeat; r++) {
    const results = [];
    for (const k of cases) {
      const threadId = randomUUID(), started = Date.now();
      const events = await askWorkspace(url, k.question, { provider, threadId }).catch(error => [{ type: 'error', text: error.message }]);
      let trace = null;
      for (let i = 0; i < 10 && !trace; i++) { trace = traceFor(threadId); if (!trace) await new Promise(res => setTimeout(res, 500)); }
      const usage=await settleSessionCost({home,threadId,turnId:events.find(e=>e.type==='session')?.turn_id??trace?.id??null},{ms:settleMs});
      const graded = { ...withSessionCost(gradeProductRun(k, events, trace),usage), thread_id: threadId, seconds: Math.round((Date.now() - started) / 100) / 10 };
      results.push(graded);
      console.log(`${graded.void ? 'VOID' : graded.pass ? 'PASS' : 'FAIL'} ${k.id} (${graded.seconds} s, ${graded.tokens?.input ?? 'n/a'} input tokens, ${graded.zooms} zooms)`);
    }
    repeats.push(results);
    console.log(`run ${r}: ${Object.entries(scorecards(results)).map(([p, c]) => `${p} ${c.accuracy ?? 'n/a'} (${c.correct}/${c.runs - c.void}, ${c.void} void)`).join(' · ')}`);
  }
  const report = { provider, at: new Date().toISOString(), code: evaluatorCode, case_set_sha256: createHash('sha256').update(JSON.stringify(cases)).digest('hex'), critic_sha256: evaluatorCritic,
    repeat, accounting:'research-session-cost/v1', cost_controls:sessionCostControls(repeats), reliability: repeatReliability(cases, repeats), controls: repeatControls(repeats), ranges: scorecardRanges(repeats), scorecards: repeats.map(scorecards), results: repeats };
  const dir = join(home, 'evals'), file = join(dir, `product-${provider}-${new Date().toISOString().replace(/[:.]/g, '-')}.json`);
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  writeFileSync(file, JSON.stringify(report, null, 1), { mode: 0o600 });
  console.log(`report: ${file}`);
  for (const [product, card] of Object.entries(report.reliability)) if (card.cases) console.log(`${product} pass^${repeat}: ${card.every_time}/${card.cases}; ${card.unavailable_attempts} unavailable attempts`);
  if (!report.controls.consistent) console.log(`No controlled comparison: ${report.controls.reasons.join('; ')}`);
  if(!report.cost_controls.consistent)console.log('No complete cost comparison: unfinished sessions or missing usage; known subtotals are retained in each run.');
  if (!report.cost_controls.consistent || !report.controls.consistent || Object.values(report.reliability).some(card => card.cases && card.every_time !== card.cases)) process.exitCode = 1;
}

const command = argv[0];
if (command === 'draft') await draft();
else if (command === 'run') await run();
else { console.error('usage: product-eval.mjs draft|run …'); process.exitCode = 2; }
