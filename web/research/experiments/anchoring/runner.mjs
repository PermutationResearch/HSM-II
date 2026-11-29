import { answerInput, hash } from './replay.mjs';
import { deterministicGrade, validateBundle, validateUsage } from './protocol.mjs';

export function random(seed) {
  let state = seed >>> 0;
  return () => { state = (Math.imul(state, 1664525) + 1013904223) >>> 0; return state / 2 ** 32; };
}

export function schedule(bundle) {
  const rand = random(bundle.protocol.limits.seed), cases = [...bundle.cases];
  for (let i = cases.length - 1; i > 0; i--) { const j = Math.floor(rand() * (i + 1)); [cases[i], cases[j]] = [cases[j], cases[i]]; }
  return cases.flatMap((fixture, index) => Array.from({ length: bundle.protocol.limits.repetitions }, (_, repetition) => {
    const arms = (index + repetition) % 2 ? ['appended', 'anchored'] : ['anchored', 'appended'];
    return arms.map(arm => ({ case_id: fixture.id, repetition, arm }));
  }).flat());
}

/** Host-supplied adapters own fresh model contexts and provider metering. The
 * runner exposes frozen tools only and never calls the live desk or promotion. */
export async function runQualification({ bundle, approval, adapter, onRecord = async () => {}, signal }) {
  validateBundle(bundle, approval);
  if (hash(adapter?.identity) !== hash({ generator: bundle.protocol.generator, grader: bundle.protocol.grader })) throw Error('Adapter identity must match the pinned models/settings');
  if (typeof adapter.generate !== 'function' || typeof adapter.grade !== 'function') throw Error('Supply independent generate and grade adapters');
  const protocol = bundle.protocol, rows = [], ledger = [], contexts = new Set();
  const budget = { tokens: 0, cost_usd: 0 };
  let stop_reason = null;
  const exceeded = () => budget.tokens >= protocol.budget.max_total_tokens || budget.cost_usd >= protocol.budget.max_total_cost_usd;
  const frozenTools = fixture => Object.freeze({
    get: id => {
      const record = fixture.frozen_evidence.find(r => r.id === id);
      if (!record) throw Error('Evidence was not frozen: ' + id);
      return JSON.parse(record.body);
    },
    call: (name, args) => {
      const record = fixture.frozen_evidence.find(r => r.tool === name && hash(JSON.parse(r.args)) === hash(args));
      if (!record) throw Error('Tool request was not frozen: ' + name);
      return JSON.parse(record.body);
    },
    catalog: fixture.frozen_evidence.map(({ id, tool, args }) => ({ id, tool, args: JSON.parse(args) })),
  });
  async function invoke(stage, fn, input, purpose) {
    const calls = [], pin = stage === 'grader' ? protocol.grader : protocol.generator;
    const controller = new AbortController();
    const combined = signal ? AbortSignal.any([signal, controller.signal]) : controller.signal;
    let response = null, error = null;
    const onUsage = call => {
      try {
        validateUsage(call, pin, stage);
        if (!call.context_id || contexts.has(call.context_id) || ledger.some(c => c.request_id === call.request_id)) throw Error('Each provider call needs a fresh context and unique request id');
      } catch (error) { stop_reason = 'invalid_usage'; throw error; }
      // Each event represents one complete provider request, including cache
      // input. Repairs/retries inside an adapter must emit their own events.
      contexts.add(call.context_id); ledger.push(call); calls.push(call);
      budget.tokens += call.input_tokens + call.output_tokens; budget.cost_usd += call.cost_usd;
      if (exceeded()) controller.abort(Error('Experiment budget reached'));
    };
    try { response = await fn(input, { pin, purpose, signal: combined, onUsage }); }
    catch (e) { error = String(e.message ?? e); }
    if (!calls.length) { stop_reason = 'missing_usage'; error ??= 'Provider did not report complete usage'; }
    if (exceeded()) stop_reason = 'budget';
    if (signal?.aborted) stop_reason = 'cancelled';
    return { response, calls, error };
  }
  for (const item of schedule(bundle)) {
    if (stop_reason || signal?.aborted) { stop_reason ??= 'cancelled'; break; }
    const fixture = bundle.cases.find(c => c.id === item.case_id);
    const row = { ...item, bundle_sha256: hash(bundle), status: 'failed', correct: false, attempts: [], grading: null };
    for (let attempt = 0; attempt < protocol.limits.max_attempts && !stop_reason; attempt++) {
      const prior = row.attempts.at(-1);
      const input = {
        ...answerInput(fixture, item.arm), system: protocol.prompt.text,
        tools: frozenTools(fixture),
        ...(prior ? { repair: { previous_response: prior.response, errors: prior.deterministic?.errors ?? [prior.error] } } : {}),
      };
      const generated = await invoke('generator', adapter.generate, input, attempt ? 'retry' : 'answer');
      const deterministic = generated.error ? { passed: false, errors: [generated.error] } : deterministicGrade(fixture, generated.response);
      row.attempts.push({ ...generated, deterministic });
      if (stop_reason) break;
      if (!deterministic.passed) continue;
      // No arm name, insertion position, old answer, history, or prior grade.
      const graded = await invoke('grader', adapter.grade, {
        system: protocol.grader_prompt.text, question: fixture.question,
        answer: generated.response.answer, claims: generated.response.claims,
        evidence: structuredClone(fixture.frozen_evidence),
        criteria: [...protocol.grading.criteria, ...fixture.criteria],
      }, 'grade');
      row.grading = graded;
      const grade = graded.response;
      if (!graded.error && !stop_reason && typeof grade?.passed === 'boolean' && typeof grade.rationale === 'string' && grade.rationale.trim()) {
        row.correct = grade.passed; row.status = 'graded';
      } else row.status = 'grading_error';
      // Semantic grading is final; its results never become answerer retries.
      break;
    }
    rows.push(row); await onRecord(structuredClone(row));
  }
  return {
    schema: 'anchoring-results/v1', bundle_sha256: hash(bundle),
    enforcement: 'unenforced', adoption: 'not_adopted',
    evidence_eligibility: { adopted_evidence: false, product_cases: false, reporting: false },
    expected_records: bundle.cases.length * protocol.limits.repetitions * 2,
    complete: !stop_reason && rows.length === bundle.cases.length * protocol.limits.repetitions * 2,
    stop_reason, budget, rows,
  };
}
