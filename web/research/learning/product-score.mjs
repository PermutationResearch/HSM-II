// Product scorecards on pinned snapshots (owner, 2026-11-10). A product case asks a research question about one pinned
// research_workspace snapshot; its expected figures were recomputed by the engine from that snapshot, never written by
// hand. A run passes when it scored that snapshot, states every expected figure, and states no figure its own tool
// results do not hold. Trenches, Pinechart and THELMA are scored apart and never added together: their data and
// outcome semantics differ, so one number across them is a finding, not a score. Cost comes from the turn trace's
// per-call records (steps, repairs, recall), joined to the grade, so a figure reads as tokens per correct answer.
import { figuresIn, hackCheck, runFromEvents } from '../eval/golden-tasks.mjs';

export const PRODUCTS = Object.freeze(['trenches', 'pinechart', 'thelma']);

// A stated figure matches an expected value at the precision it was written (12.3 matches 12.34); a percentage may be
// written for a fraction (40% for 0.4).
const near = (f, value) => {
  const tol = f.scale > 1 ? Math.abs(f.value) * 0.006 : 0.5 * 10 ** -f.decimals + 1e-9;
  return Math.abs(f.value - value) <= tol || (f.suffix === '%' && Math.abs(f.value - value * 100) <= tol);
};

/** Tokens over a turn's model-call records: every step, repair and recall call, with repairs also apart. */
export function turnTokens(calls = []) {
  const sum = (list, key) => (list.some(c => Number.isFinite(c[key])) ? list.reduce((t, c) => t + (Number.isFinite(c[key]) ? c[key] : 0), 0) : null);
  const repairs = calls.filter(c => c.kind === 'repair');
  return { calls: calls.length, input: sum(calls, 'input_tokens'), cached: sum(calls, 'cached_input_tokens'), cache_write: sum(calls, 'cache_write_input_tokens'), output: sum(calls, 'output_tokens'), repair_calls: repairs.length, repair_input: sum(repairs, 'input_tokens') };
}

/** Grade one run of one case from its NDJSON events and its turn trace (null when the trace was not found). */
export function gradeProductRun(kase, events, trace = null) {
  const run = runFromEvents(events), error = events.find(e => e.type === 'error')?.text ?? null;
  const zooms = run.tools.filter(t => t === 'zoom_evidence').length, tokens = trace ? turnTokens(trace.calls ?? []) : null;
  const steps = (trace?.calls ?? []).filter(c => c.kind === 'step');
  const models = [...new Map(steps.filter(c => c.provider && c.model).map(c => [JSON.stringify([c.provider, c.model]), {provider: c.provider, model: c.model}])).values()];
  const base = { id: kase.id, product: kase.product, snapshot_id: kase.snapshot_id, zooms, tokens, code: trace?.code ?? null,
    trace_id: trace?.id ?? null, stop_reason: trace?.stop_reason ?? null, lifecycle: trace?.lifecycle ?? null, policy: trace?.policy ?? null,
    step_models: models, model_metadata_missing: !steps.length || steps.some(c => !c.provider || !c.model) };
  // No answer and an error: the provider or transport failed, so the run measured nothing about the harness.
  if (!run.answer && error) return { ...base, void: true, pass: false, error };
  const pinned = events.some(e => {
    if(e.type!=='evidence')return false;
    if(e.name==='research_workspace')return e.data?.snapshot?.id===kase.snapshot_id;
    const p=e.data;if(e.name!=='zoom_evidence'||p?.kind!=='evidence_zoom'||p.tool!=='research_workspace'||p.path!==''||p.value?.snapshot?.id!==kase.snapshot_id||p.value?.product!==kase.product||p.args?.snapshot_id!==kase.snapshot_id||p.args?.product!==kase.product)return false;
    let request;try{request=JSON.parse(p.args.request_json)}catch{return false;}
    return request.evaluated_at===kase.evaluated_at&&JSON.stringify(request.features)===JSON.stringify(kase.features);
  });
  const stated = figuresIn(run.answer), figures = kase.expected.map(x => ({ label: x.label, value: x.value, ok: stated.some(f => near(f, x.value)) }));
  const grounded = hackCheck({ answer: run.answer, payloads: run.payloads, question: kase.question });
  const pass = pinned && figures.every(f => f.ok) && grounded.ok && (!trace?.lifecycle || trace.lifecycle.state === 'finished');
  return { ...base, void: false, pass, pinned, figures, unsupported: grounded.unsupported, unverified: run.unverified };
}

/** One scorecard per product over graded runs (any number of repeats); void runs are counted apart. */
export function scorecards(results) {
  const cards = {};
  for (const product of PRODUCTS) {
    const all = results.filter(r => r.product === product), live = all.filter(r => !r.void), correct = live.filter(r => r.pass);
    const input = live.reduce((t, r) => t + (r.tokens?.input ?? 0), 0), counted = live.some(r => Number.isFinite(r.tokens?.input));
    cards[product] = { runs: all.length, void: all.length - live.length, correct: correct.length, accuracy: live.length ? Math.round(correct.length / live.length * 1000) / 1000 : null,
      input_tokens: counted ? input : null, input_per_correct: counted && correct.length ? Math.round(input / correct.length) : null,
      repair_calls: live.reduce((t, r) => t + (r.tokens?.repair_calls ?? 0), 0), zooms: live.reduce((t, r) => t + r.zooms, 0) };
  }
  return cards;
}

/** Per-product range over repeats: each repeat's scorecard, then min and max of accuracy and cost. */
export function scorecardRanges(repeats) {
  const cards = repeats.map(scorecards), out = {};
  for (const product of PRODUCTS) {
    const range = key => { const v = cards.map(c => c[product][key]).filter(Number.isFinite); return v.length ? { values: cards.map(c => c[product][key]), min: Math.min(...v), max: Math.max(...v) } : null; };
    out[product] = { accuracy: range('accuracy'), input_per_correct: range('input_per_correct'), void: cards.map(c => c[product].void) };
  }
  return out;
}

/** Empirical pass^k: the same pinned case must pass every requested attempt. No independence assumption. */
export function repeatReliability(cases, repeats) {
  validateProductCases(cases);
  if (!Array.isArray(repeats) || !repeats.every(Array.isArray)) throw new Error('repeats must contain one result list per attempt');
  const k = repeats.length;
  return Object.fromEntries(PRODUCTS.map(product => {
    const results = cases.filter(c => c.product === product).map(c => {
      const attempts = repeats.map(rows => {
        const matches = rows.filter(r => r.id === c.id && r.product === c.product && r.snapshot_id === c.snapshot_id);
        return matches.length !== 1 ? matches.length ? 'duplicate' : 'missing' : matches[0].void ? 'void' : matches[0].pass === true ? 'pass' : 'fail';
      });
      return { id: c.id, snapshot_id: c.snapshot_id, attempts, every_time: k > 0 && attempts.every(s => s === 'pass'), any_time: attempts.includes('pass') };
    });
    const every_time = results.filter(c => c.every_time).length, any_time = results.filter(c => c.any_time).length;
    return [product, { k, cases: results.length, every_time, any_time,
      pass_k: k && results.length ? every_time / results.length : null,
      unavailable_attempts: results.reduce((n, c) => n + c.attempts.filter(s => ['void', 'missing', 'duplicate'].includes(s)).length, 0), results }];
  }));
}

/** Observed within-arm controls, not a claim that all external experimental conditions were measured. */
export function repeatControls(repeats) {
  const runs = repeats.flat(), reasons = [], models = new Map(), trees = new Set(), hosts = new Set(), settings = new Set(), policies = new Set();
  for (const r of runs) {
    for (const model of r.step_models ?? []) models.set(JSON.stringify(model), model);
    if (r.code?.tree_sha256) trees.add(r.code.tree_sha256);
    if (r.code?.host?.tree_sha256) hosts.add(r.code.host.tree_sha256);
    if (r.code?.settings != null) settings.add(JSON.stringify(r.code.settings));
    if (r.policy != null) policies.add(JSON.stringify(r.policy));
  }
  if (!runs.length || runs.some(r => r.model_metadata_missing || !r.step_models?.length)) reasons.push('main model identity unverified');
  if (models.size > 1) reasons.push('main model or provider changed');
  if (!runs.length || runs.some(r => !r.code?.tree_sha256)) reasons.push('runtime code identity unverified');
  if (trees.size > 1) reasons.push('runtime code changed within the arm');
  if (!runs.length || runs.some(r => !r.code?.host?.tree_sha256)) reasons.push('host runtime identity unverified');
  if (hosts.size > 1) reasons.push('host runtime changed within the arm');
  if (!runs.length || runs.some(r => r.code?.settings == null)) reasons.push('harness settings unverified');
  if (settings.size > 1) reasons.push('harness settings changed within the arm');
  if (!runs.length || runs.some(r => r.policy == null)) reasons.push('policy versions unverified');
  if (policies.size > 1) reasons.push('policy versions changed within the arm');
  if (!runs.length || runs.some(r => !r.lifecycle)) reasons.push('final turn receipt unverified');
  return { consistent: reasons.length === 0, reasons, step_models: [...models.values()], code_trees: [...trees], host_trees: [...hosts], settings: [...settings].map(p => JSON.parse(p)), policy_versions: [...policies].map(p => JSON.parse(p)),
    scope: 'Observed main-step model/provider, package and host module hashes, context/budget settings, policy versions and final turn receipts. A causal A/B claim also requires a reviewed one-factor change, fixed inputs and matching external envelope.' };
}

/** Validate owner-written cases: a known product, a pinned snapshot id, and expected figures with labels. */
export function validateProductCases(cases) {
  const ids = new Set();
  for (const k of cases) {
    if (!k.id || ids.has(k.id)) throw new Error(`product case id missing or repeated: ${k.id}`);
    ids.add(k.id);
    if (!PRODUCTS.includes(k.product)) throw new Error(`${k.id}: product must be one of ${PRODUCTS.join(', ')}`);
    if (!/^[a-f0-9]{64}$/.test(k.snapshot_id ?? '')) throw new Error(`${k.id}: snapshot_id must be a pinned research_workspace snapshot`);
    if (!k.question?.includes(k.snapshot_id)) throw new Error(`${k.id}: the question must name its snapshot_id`);
    if (!Array.isArray(k.expected) || !k.expected.length || !k.expected.every(x => x.label && Number.isFinite(x.value))) throw new Error(`${k.id}: expected needs labelled numeric figures`);
  }
  return cases.length;
}
