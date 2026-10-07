/**
 * Ax (DSPy-style) runner for the claude-harness.
 *
 * Ax five components → compound AI (docs/company-os/ax-harness-evolution-stack.md §0):
 *   Optimizers→Evals, Signatures→Interface, LMs→Inference,
 *   Modules→Call graph, Adapters→Rendering.
 *
 * Why this exists: the harness's job is to drive an agent worker behind HSM's
 * Gate. The existing `runner.ts` does that via Claude Code subprocess. This
 * file adds an *additive* alternative path: a typed Ax program whose output is
 * a structured, governable artifact — `{ answer, confidence, ship }` — that
 * the Gate can verify deterministically without parsing free-form text.
 *
 * Two operations are exposed:
 *   • runAxTurn      — one typed turn; emits CompletionEvents (NDJSON-friendly).
 *   • optimizeAxTurn — AxGEPA over a labeled trainset; emits CompletionEvents
 *                     including the Pareto front summary.
 *
 * Both emit the same `CompletionEvent` shape `runner.ts` does, so downstream
 * Rust gate / Company Console parsing is unchanged.
 *
 * Scope (deliberately bounded — see session discipline):
 *   • AxGEPA only (not AxACE).
 *   • One demo-turn signature (not a full program graph).
 *   • Additive — does not replace the Claude Code runner.
 */

import { AxAI, AxGEPA, ax } from '@ax-llm/ax';
import type { AxAIArgs } from '@ax-llm/ax';
import type {
  AxOptimizeRequest,
  AxRunRequest,
  AxTurnOutput,
  CompletionEvent,
  HostModelBinding,
} from './types.js';
import { validateHostModelBinding } from './runner.js';

// ── Provider resolution ─────────────────────────────────────────────────────

interface ResolvedAxProvider {
  name: 'anthropic' | 'google-gemini' | 'grok' | 'ollama' | 'openai' | 'openrouter';
  apiKey: string;
  model?: string;
  url?: string;
}

function resolveProvider(
  override: Pick<AxRunRequest, 'provider' | 'api_key' | 'model' | 'url'>,
  binding: HostModelBinding,
): ResolvedAxProvider {
  validateHostModelBinding(binding);
  // Ax owns a direct inference client, not a callback into a live Codex or
  // Claude host. Refuse host-only identities here instead of aliasing them to
  // `openai`/`anthropic`, which would route tokens through a different
  // provider than the host selected.
  if (binding.source === 'codex_host' || binding.source === 'claude_host') {
    throw new Error(
      `Ax direct inference cannot execute host-only binding ${binding.source}; use the host executor surface`,
    );
  }
  const bindingProvider = binding.provider === 'claude'
    ? 'anthropic'
    : binding.provider === 'codex'
      ? 'openai'
      : binding.provider.trim();
  const requestedProvider = override?.provider?.trim();
  if (requestedProvider && requestedProvider !== bindingProvider && requestedProvider !== binding.provider) {
    throw new Error(`Ax provider ${requestedProvider} contradicts host model binding provider ${binding.provider}`);
  }
  const name = resolveAxProviderName(bindingProvider);
  const url =
    override?.url?.trim() ||
    process.env['OLLAMA_URL']?.trim() ||
    process.env['HSM_AX_OLLAMA_URL']?.trim() ||
    undefined;
  if (name === 'ollama') {
    const model = binding.effective_model.trim();
    let base = (url ?? 'http://127.0.0.1:11434').replace(/\/$/, '');
    if (!base.endsWith('/v1')) {
      base = `${base}/v1`;
    }
    return { name, apiKey: '', model, url: base };
  }
  const apiKey =
    override?.api_key?.trim() ||
    process.env['HSM_AX_API_KEY']?.trim() ||
    process.env['ANTHROPIC_API_KEY']?.trim() ||
    process.env['OPENAI_API_KEY']?.trim() ||
    '';
  if (!apiKey) {
    throw new Error(
      `Ax provider key missing: set HSM_AX_API_KEY (or ANTHROPIC_API_KEY/OPENAI_API_KEY), or pass api_key in the request body. Provider=${name}.`,
    );
  }
  const model = binding.effective_model.trim();
  if (override?.model?.trim() && override.model.trim() !== model) {
    throw new Error('Ax request model contradicts immutable host model binding');
  }
  return { name, apiKey, model, url };
}

function resolveAxProviderName(name: string): ResolvedAxProvider['name'] {
  switch (name.toLowerCase()) {
    case 'anthropic':
      return 'anthropic';
    case 'google':
    case 'gemini':
      return 'google-gemini';
    case 'grok':
    case 'xai':
      return 'grok';
    case 'ollama':
      return 'ollama';
    case 'openai':
      return 'openai';
    case 'openrouter':
      return 'openrouter';
    default:
      throw new Error(`Ax direct inference does not support provider ${name}`);
  }
}

function buildAxAI(provider: ResolvedAxProvider): AxAI {
  const config = { model: provider.model };
  const options = provider.name === 'ollama'
    ? {
      name: provider.name,
      apiKey: provider.apiKey,
      url: provider.url,
      config,
    }
    : {
      name: provider.name,
      apiKey: provider.apiKey,
      apiURL: provider.url,
      config,
    };
  // SAFETY: resolveAxProviderName allowlists the provider and Company OS binds
  // the exact model string. Ax's closed model enums lag valid provider IDs, so
  // this single adapter assertion preserves that string for Ax's runtime.
  return AxAI.create(options as AxAIArgs<string>);
}

// ── Demo-turn signature ─────────────────────────────────────────────────────
//
// The structural argument for the Gate demo: a typed signature whose output
// includes an explicit ship/block classifier the Gate can check deterministically.
// String DSL form per Ax docs.
const DEMO_TURN_SIGNATURE =
  'task:string -> answer:string, confidence:number, ship:class "approve, block"';

function buildDemoTurnProgram() {
  return ax(DEMO_TURN_SIGNATURE);
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function parseAxTurnOutput(value: unknown): AxTurnOutput {
  if (!isRecord(value)) {
    throw new Error('Ax returned a non-object turn result');
  }
  const answer = value['answer'];
  const confidence = value['confidence'];
  const ship = value['ship'];
  if (typeof answer !== 'string' || typeof confidence !== 'number' || !Number.isFinite(confidence)
      || (ship !== 'approve' && ship !== 'block')) {
    throw new Error('Ax returned an invalid structured turn result');
  }
  return { answer, confidence, ship };
}

// ── Event emission helpers ──────────────────────────────────────────────────

function evt(
  partial: Partial<CompletionEvent> & { event_type: string; success: boolean; message: string },
  binding?: HostModelBinding,
): CompletionEvent {
  return {
    ts_ms: Date.now(),
    ...(binding
      ? {
          host_model_binding: binding,
          provider: binding.provider,
          model: binding.effective_model,
          requested_model: binding.requested_model ?? undefined,
          effective_model: binding.effective_model,
          model_source: binding.source,
          fallback_reason: binding.fallback_reason,
        }
      : {}),
    ...partial,
  };
}

// ── runAxTurn ───────────────────────────────────────────────────────────────

export async function* runAxTurn(req: AxRunRequest): AsyncGenerator<CompletionEvent> {
  if (!req.host_model_binding) {
    yield evt({
      event_type: 'ax_turn_complete',
      task_key: req.task_id,
      success: false,
      message: 'Ax requires an authenticated host_model_binding',
      harness_state: 'failed',
    });
    return;
  }
  const binding = req.host_model_binding;
  yield evt({
    event_type: 'ax_turn_start',
    task_key: req.task_id,
    success: true,
    message: `ax turn start (signature: ${DEMO_TURN_SIGNATURE})`,
    harness_state: 'running',
  }, binding);

  let provider: ResolvedAxProvider;
  let llm: AxAI;
  try {
    provider = resolveProvider(req, binding);
    llm = buildAxAI(provider);
  } catch (err) {
    yield evt({
      event_type: 'ax_turn_complete',
      task_key: req.task_id,
      success: false,
      message: String(err),
      harness_state: 'failed',
    }, binding);
    return;
  }

  const program = buildDemoTurnProgram();
  try {
    const result = parseAxTurnOutput(await program.forward(llm, { task: req.task }));
    yield evt({
      event_type: 'ax_turn_assistant',
      task_key: req.task_id,
      success: true,
      message: result.answer,
      output_len: result.answer?.length ?? 0,
      interaction: {
        confidence: result.confidence,
        ship: result.ship,
      },
    }, binding);
    yield evt({
      event_type: 'ax_turn_complete',
      task_key: req.task_id,
      success: true,
      message: `ship=${result.ship} confidence=${(result.confidence ?? 0).toFixed(2)}`,
      harness_state: 'completed',
      interaction: { answer: result.answer, confidence: result.confidence, ship: result.ship },
    }, binding);
  } catch (err) {
    yield evt({
      event_type: 'ax_turn_complete',
      task_key: req.task_id,
      success: false,
      message: String(err),
      harness_state: 'failed',
    }, binding);
  }
}

// ── optimizeAxTurn (AxGEPA) ─────────────────────────────────────────────────

export async function* optimizeAxTurn(
  req: AxOptimizeRequest,
): AsyncGenerator<CompletionEvent> {
  if (!req.host_model_binding) {
    yield evt({
      event_type: 'ax_optimize_complete',
      task_key: req.task_id,
      success: false,
      message: 'Ax optimization requires an authenticated host_model_binding',
      harness_state: 'failed',
    });
    return;
  }
  const binding = req.host_model_binding;
  if (!Array.isArray(req.trainset) || req.trainset.length === 0) {
    yield evt({
      event_type: 'ax_optimize_complete',
      task_key: req.task_id,
      success: false,
      message: 'trainset is required and must be non-empty',
      harness_state: 'failed',
    }, binding);
    return;
  }

  yield evt({
    event_type: 'ax_optimize_start',
    task_key: req.task_id,
    success: true,
    message: `AxGEPA over ${req.trainset.length} examples, trials=${req.num_trials ?? 8}`,
    harness_state: 'running',
    interaction: { signature: DEMO_TURN_SIGNATURE },
  }, binding);

  let provider: ResolvedAxProvider;
  let llm: AxAI;
  try {
    provider = resolveProvider(req, binding);
    llm = buildAxAI(provider);
  } catch (err) {
    yield evt({
      event_type: 'ax_optimize_complete',
      task_key: req.task_id,
      success: false,
      message: String(err),
      harness_state: 'failed',
    }, binding);
    return;
  }

  // Optimize the typed demo signature directly. Keeping the expected label in
  // the example lets the metric compare it without sending it to the model.
  const demoProgram = buildDemoTurnProgram();

  const optimizer = new AxGEPA({
    studentAI: llm,
    teacherAI: llm,
    numTrials: req.num_trials ?? 8,
  });

  try {
    const result = await optimizer.compile(
      demoProgram,
      req.trainset.map((example) => ({ task: example.task, expected_ship: example.expected_ship })),
      async ({ prediction, example }) => {
        const parsedPrediction = parseAxTurnOutput(prediction);
        const expectedShip = example['expected_ship'];
        if (expectedShip !== 'approve' && expectedShip !== 'block') {
          throw new Error('AxGEPA example is missing a valid expected_ship label');
        }
        return { accuracy: parsedPrediction.ship === expectedShip ? 1 : 0 };
      },
    );
    yield evt({
      event_type: 'ax_optimize_complete',
      task_key: req.task_id,
      success: true,
      message: 'AxGEPA compile complete',
      harness_state: 'completed',
      interaction: {
        paretoFrontSize: result?.paretoFrontSize,
        hypervolume: result?.hypervolume,
        // paretoFront can be large — cap to a small preview for the event stream.
        paretoFrontPreview:
          Array.isArray(result?.paretoFront) ? result.paretoFront.slice(0, 5) : null,
      },
    }, binding);
  } catch (err) {
    yield evt({
      event_type: 'ax_optimize_complete',
      task_key: req.task_id,
      success: false,
      message: String(err),
      harness_state: 'failed',
    }, binding);
  }
}
