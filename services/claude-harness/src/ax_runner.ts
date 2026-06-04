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

import { AxAI, AxGEPA, ax, flow } from '@ax-llm/ax';
import type {
  AxOptimizeRequest,
  AxRunRequest,
  AxTrainExample,
  AxTurnOutput,
  CompletionEvent,
} from './types.js';

// ── Provider resolution ─────────────────────────────────────────────────────

interface ResolvedAxProvider {
  name: string;
  apiKey: string;
  model?: string;
  url?: string;
}

function resolveProvider(
  override?: Pick<AxRunRequest, 'provider' | 'api_key' | 'model' | 'url'>,
): ResolvedAxProvider {
  const name =
    override?.provider?.trim() ||
    process.env['HSM_AX_PROVIDER']?.trim() ||
    (process.env['HSM_AGENT_CHAT_PROVIDER'] === 'ollama' ? 'ollama' : 'anthropic');
  const url =
    override?.url?.trim() ||
    process.env['OLLAMA_URL']?.trim() ||
    process.env['HSM_AX_OLLAMA_URL']?.trim() ||
    undefined;
  if (name === 'ollama') {
    const model =
      override?.model?.trim() ||
      process.env['HSM_AX_MODEL']?.trim() ||
      process.env['HSM_AGENT_CHAT_MODEL']?.trim() ||
      process.env['OLLAMA_MODEL']?.trim() ||
      undefined;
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
  const model =
    override?.model?.trim() || process.env['HSM_AX_MODEL']?.trim() || undefined;
  return { name, apiKey, model, url };
}

function buildAxAI(p: ResolvedAxProvider): unknown {
  // AxAI's `name` is provider-typed in Ax's d.ts; cast at the boundary so we
  // accept the env-driven string without coupling this file to Ax's provider
  // enum. Ax validates the name at runtime.
  const config: Record<string, unknown> = { name: p.name };
  if (p.apiKey) config['apiKey'] = p.apiKey;
  if (p.model) config['config'] = { model: p.model };
  if (p.url) config['url'] = p.url;
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  return new (AxAI as any)(config);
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

// ── Event emission helpers ──────────────────────────────────────────────────

function evt(partial: Partial<CompletionEvent> & { event_type: string; success: boolean; message: string }): CompletionEvent {
  return {
    ts_ms: Date.now(),
    ...partial,
  };
}

// ── runAxTurn ───────────────────────────────────────────────────────────────

export async function* runAxTurn(req: AxRunRequest): AsyncGenerator<CompletionEvent> {
  yield evt({
    event_type: 'ax_turn_start',
    task_key: req.task_id,
    success: true,
    message: `ax turn start (signature: ${DEMO_TURN_SIGNATURE})`,
    harness_state: 'running',
  });

  let provider: ResolvedAxProvider;
  let llm: unknown;
  try {
    provider = resolveProvider(req);
    llm = buildAxAI(provider);
  } catch (err) {
    yield evt({
      event_type: 'ax_turn_complete',
      task_key: req.task_id,
      success: false,
      message: String(err),
      harness_state: 'failed',
    });
    return;
  }

  const program = buildDemoTurnProgram();
  try {
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    const result = (await (program as any).forward(llm, { task: req.task })) as AxTurnOutput;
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
    });
    yield evt({
      event_type: 'ax_turn_complete',
      task_key: req.task_id,
      success: true,
      message: `ship=${result.ship} confidence=${(result.confidence ?? 0).toFixed(2)}`,
      harness_state: 'completed',
      interaction: { answer: result.answer, confidence: result.confidence, ship: result.ship },
    });
  } catch (err) {
    yield evt({
      event_type: 'ax_turn_complete',
      task_key: req.task_id,
      success: false,
      message: String(err),
      harness_state: 'failed',
    });
  }
}

// ── optimizeAxTurn (AxGEPA) ─────────────────────────────────────────────────

export async function* optimizeAxTurn(
  req: AxOptimizeRequest,
): AsyncGenerator<CompletionEvent> {
  if (!Array.isArray(req.trainset) || req.trainset.length === 0) {
    yield evt({
      event_type: 'ax_optimize_complete',
      task_key: req.task_id,
      success: false,
      message: 'trainset is required and must be non-empty',
      harness_state: 'failed',
    });
    return;
  }

  yield evt({
    event_type: 'ax_optimize_start',
    task_key: req.task_id,
    success: true,
    message: `AxGEPA over ${req.trainset.length} examples, trials=${req.num_trials ?? 8}`,
    harness_state: 'running',
    interaction: { signature: DEMO_TURN_SIGNATURE },
  });

  let provider: ResolvedAxProvider;
  let llm: unknown;
  try {
    provider = resolveProvider(req);
    llm = buildAxAI(provider);
  } catch (err) {
    yield evt({
      event_type: 'ax_optimize_complete',
      task_key: req.task_id,
      success: false,
      message: String(err),
      harness_state: 'failed',
    });
    return;
  }

  // Single-node flow wrapping the demo-turn signature — matches Ax's published
  // AxGEPA example. The metric scores `ship` accuracy on labeled examples.
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const demoFlow = (flow as any)()
    .n('demo', DEMO_TURN_SIGNATURE)
    .e('demo', (s: { task: string }) => ({ task: s.task }))
    .m((s: { demoResult: AxTurnOutput }) => ({
      answer: s.demoResult.answer,
      confidence: s.demoResult.confidence,
      ship: s.demoResult.ship,
    }));

  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const optimizer = new (AxGEPA as any)({
    studentAI: llm,
    teacherAI: llm,
    numTrials: req.num_trials ?? 8,
  });

  try {
    const result = await optimizer.compile(
      demoFlow,
      req.trainset.map((e: AxTrainExample) => ({ task: e.task, ship: e.expected_ship })),
      async ({
        prediction,
        example,
      }: {
        prediction: AxTurnOutput;
        example: AxTrainExample;
      }) => ({
        accuracy: prediction.ship === example.expected_ship ? 1 : 0,
      }),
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
    });
  } catch (err) {
    yield evt({
      event_type: 'ax_optimize_complete',
      task_key: req.task_id,
      success: false,
      message: String(err),
      harness_state: 'failed',
    });
  }
}
