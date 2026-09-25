import { createHash } from 'node:crypto';

/**
 * Host-side, provider-neutral bounded-decision seam for executor kernels.
 *
 * The kernel owns the candidate labels, fallback, recovery route, and durable
 * receipt. A judge may only choose among those labels; it never grants a
 * capability or turns unconfirmed execution evidence into success.
 */
export const KERNEL_JUDGE_RECEIPT_SCHEMA = 'hsm.executor.judge_receipt.v1' as const;
export const KERNEL_STOP_CLASSIFICATION_SCHEMA = 'hsm.executor.kernel_stop.v1' as const;

export type KernelJudgeProvider = 'openjev' | 'pinned';

// Keep `choices` as the inference source for TChoice. Otherwise TypeScript
// narrows the whole candidate set to the single fallback literal.
type NoInferChoice<T> = [T][T extends unknown ? 0 : never];

export interface KernelJudgeFallback<TChoice extends string = string> {
  /** A host-owned label used when every earlier adapter is unavailable. */
  choice: TChoice;
  /** Stable, secret-free explanation of why the host chose the fallback. */
  reasonCode: string;
  /**
   * Host-supplied conditional probability for the pinned choice. Omit for a
   * deterministic 1.0 decision. This is never presented as model calibration.
   */
  probability?: number;
}

export interface KernelJudgeRequest<TChoice extends string = string> {
  /** Structured, bounded facts. This is evidence, not a free-form prompt. */
  state: unknown;
  instructions: string;
  /** Mutually exclusive labels and host-owned criteria for each label. */
  choices: Record<TChoice, unknown>;
  /** Required so the primitive remains useful without Open JEV. */
  fallback: KernelJudgeFallback<NoInferChoice<TChoice>>;
}

/** The stable receipt emitted by every adapter. */
export interface KernelJudgeReceipt<TChoice extends string = string> {
  schema: typeof KERNEL_JUDGE_RECEIPT_SCHEMA;
  choice: TChoice;
  confidence: number;
  probabilities: Record<TChoice, number>;
  provider: KernelJudgeProvider;
  model: string;
  latencyMs: number;
  /** True only when the host-owned pinned adapter supplied the answer. */
  fallback: boolean;
  /** Digests bind evidence without retaining potentially sensitive state. */
  stateDigest: string;
  instructionsDigest: string;
  choiceSetDigest: string;
}

/**
 * The one public judge interface. Adapters are deliberately internal details
 * of this deep module; callers depend only on `judge(request)`.
 */
export interface KernelJudge {
  judge<TChoice extends string>(
    request: KernelJudgeRequest<TChoice>,
  ): Promise<KernelJudgeReceipt<TChoice>>;
}

/** An adapter occupies the provider seam behind the stable judge interface. */
export interface KernelJudgeAdapter extends KernelJudge {
  readonly provider: KernelJudgeProvider;
}

export class KernelJudgeError extends Error {}

function jsonText(value: unknown): string {
  const encoded = JSON.stringify(value);
  if (encoded === undefined) throw new KernelJudgeError('judge state must be JSON-serializable');
  return encoded;
}

function digest(value: string): string {
  return createHash('sha256').update(value).digest('hex');
}

function labels<TChoice extends string>(request: KernelJudgeRequest<TChoice>): TChoice[] {
  return Object.keys(request.choices) as TChoice[];
}

function probabilityMap<TChoice extends string>(
  choiceLabels: readonly TChoice[],
  selected: TChoice,
  confidence: number,
): Record<TChoice, number> {
  const remainder = choiceLabels.filter((label) => label !== selected);
  const otherProbability = remainder.length === 0 ? 0 : (1 - confidence) / remainder.length;
  return Object.fromEntries(
    choiceLabels.map((label) => [label, label === selected ? confidence : otherProbability]),
  ) as Record<TChoice, number>;
}

function receiptBase<TChoice extends string>(request: KernelJudgeRequest<TChoice>): Pick<
  KernelJudgeReceipt<TChoice>,
  'schema' | 'stateDigest' | 'instructionsDigest' | 'choiceSetDigest'
> {
  const choiceSet = labels(request)
    .sort()
    .map((label) => [label, request.choices[label]]);
  return {
    schema: KERNEL_JUDGE_RECEIPT_SCHEMA,
    stateDigest: digest(jsonText(request.state)),
    instructionsDigest: digest(request.instructions),
    choiceSetDigest: digest(jsonText(choiceSet)),
  };
}

function validateRequest<TChoice extends string>(request: KernelJudgeRequest<TChoice>): TChoice[] {
  if (!request || typeof request !== 'object') throw new KernelJudgeError('judge request is required');
  if (typeof request.instructions !== 'string' || !request.instructions.trim()) {
    throw new KernelJudgeError('judge instructions must not be empty');
  }
  const choiceLabels = labels(request);
  if (choiceLabels.length < 2 || choiceLabels.length > 255) {
    throw new KernelJudgeError(`judge choice count must be between 2 and 255, got ${choiceLabels.length}`);
  }
  if (choiceLabels.some((label) => !label.trim())) {
    throw new KernelJudgeError('judge choice labels must not be empty');
  }
  if (!request.fallback || !choiceLabels.includes(request.fallback.choice)) {
    throw new KernelJudgeError('judge fallback choice must be one of the supplied labels');
  }
  if (!request.fallback.reasonCode.trim()) {
    throw new KernelJudgeError('judge fallback reason code must not be empty');
  }
  const confidence = request.fallback.probability ?? 1;
  if (!Number.isFinite(confidence) || confidence < 0 || confidence > 1) {
    throw new KernelJudgeError('judge fallback probability must be finite and within [0, 1]');
  }
  // The selected label is required to be distribution-maximal. This retains a
  // coherent categorical result even when a caller pins a non-1.0 score.
  if (confidence + 1e-9 < 1 / choiceLabels.length) {
    throw new KernelJudgeError('judge fallback probability cannot make its selected label non-maximal');
  }
  jsonText(request.state);
  return choiceLabels;
}

/** Throws unless a provider response exactly satisfies the requested contract. */
export function validateKernelJudgeReceipt<TChoice extends string>(
  receipt: KernelJudgeReceipt<TChoice>,
  request: KernelJudgeRequest<TChoice>,
): void {
  const choiceLabels = validateRequest(request);
  if (!receipt || receipt.schema !== KERNEL_JUDGE_RECEIPT_SCHEMA) {
    throw new KernelJudgeError('judge receipt has an unknown schema');
  }
  if (receipt.provider !== 'openjev' && receipt.provider !== 'pinned') {
    throw new KernelJudgeError('judge receipt has an unknown provider');
  }
  if (!choiceLabels.includes(receipt.choice)) {
    throw new KernelJudgeError('judge selected an unknown choice');
  }
  const receiptLabels = Object.keys(receipt.probabilities).sort();
  if (
    receiptLabels.length !== choiceLabels.length
    || receiptLabels.some((label) => !choiceLabels.includes(label as TChoice))
  ) {
    throw new KernelJudgeError('judge probabilities do not cover exactly the requested choices');
  }
  const values = Object.values(receipt.probabilities) as number[];
  if (values.some((value) => !Number.isFinite(value) || value < 0 || value > 1)) {
    throw new KernelJudgeError('judge probabilities must be finite values in [0, 1]');
  }
  const sum = values.reduce((total, value) => total + value, 0);
  if (Math.abs(sum - 1) > 0.001) {
    throw new KernelJudgeError(`judge probabilities must sum to 1, got ${sum}`);
  }
  const selectedProbability = receipt.probabilities[receipt.choice];
  if (Math.abs(selectedProbability - receipt.confidence) > 0.001) {
    throw new KernelJudgeError('judge confidence contradicts the selected-label probability');
  }
  if (receipt.confidence + 0.001 < Math.max(...values)) {
    throw new KernelJudgeError('judge selected a choice that is not distribution-maximal');
  }
  if (!Number.isSafeInteger(receipt.latencyMs) || receipt.latencyMs < 0) {
    throw new KernelJudgeError('judge latency must be a non-negative safe integer');
  }
  if (!receipt.model.trim()) throw new KernelJudgeError('judge model must not be empty');
  const expected = receiptBase(request);
  if (
    receipt.stateDigest !== expected.stateDigest
    || receipt.instructionsDigest !== expected.instructionsDigest
    || receipt.choiceSetDigest !== expected.choiceSetDigest
  ) {
    throw new KernelJudgeError('judge receipt does not bind the supplied request');
  }
  if (receipt.provider === 'pinned' && !receipt.fallback) {
    throw new KernelJudgeError('pinned judge receipts must disclose fallback');
  }
  if (receipt.provider === 'openjev' && receipt.fallback) {
    throw new KernelJudgeError('Open JEV receipts must not claim fallback');
  }
}

/**
 * Host-owned deterministic fallback. It makes the primitive usable when Open
 * JEV is absent and never prompts or decodes an LLM response.
 */
export class PinnedKernelJudgeAdapter implements KernelJudgeAdapter {
  readonly provider = 'pinned' as const;

  async judge<TChoice extends string>(
    request: KernelJudgeRequest<TChoice>,
  ): Promise<KernelJudgeReceipt<TChoice>> {
    const choiceLabels = validateRequest(request);
    const confidence = request.fallback.probability ?? 1;
    const started = Date.now();
    return {
      ...receiptBase(request),
      choice: request.fallback.choice,
      confidence,
      probabilities: probabilityMap(choiceLabels, request.fallback.choice, confidence),
      provider: this.provider,
      model: `pinned:${request.fallback.reasonCode}`,
      latencyMs: Date.now() - started,
      fallback: true,
    };
  }
}

interface OpenJevWireResult {
  id?: unknown;
  type?: unknown;
  choice?: unknown;
  probabilities?: unknown;
  input_tokens?: unknown;
}

interface OpenJevWireResponse {
  results?: unknown;
  model_revision?: unknown;
  artifact_sha256?: unknown;
}

function object(value: unknown): Record<string, unknown> | undefined {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
    ? value as Record<string, unknown>
    : undefined;
}

function openJevState(value: unknown): string {
  return typeof value === 'string' ? value : jsonText(value);
}

/** Structured adapter for Open JEV's bounded `/decide` protocol. */
export class OpenJevKernelJudgeAdapter implements KernelJudgeAdapter {
  readonly provider = 'openjev' as const;
  private readonly baseUrl: string;
  private readonly timeoutMs: number;

  constructor(
    baseUrl: string,
    timeoutMs = 2_000,
    private readonly fetcher: typeof fetch = fetch,
  ) {
    let parsed: URL;
    try {
      parsed = new URL(baseUrl);
    } catch {
      throw new KernelJudgeError('OPENJEV_BASE_URL must be an absolute URL');
    }
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
      throw new KernelJudgeError('OPENJEV_BASE_URL must use http or https');
    }
    if (!Number.isSafeInteger(timeoutMs) || timeoutMs < 100 || timeoutMs > 10_000) {
      throw new KernelJudgeError('Open JEV timeout must be an integer between 100 and 10000ms');
    }
    this.baseUrl = parsed.toString().replace(/\/$/, '');
    this.timeoutMs = timeoutMs;
  }

  async judge<TChoice extends string>(
    request: KernelJudgeRequest<TChoice>,
  ): Promise<KernelJudgeReceipt<TChoice>> {
    const choiceLabels = validateRequest(request);
    if (choiceLabels.length > 8) {
      throw new KernelJudgeError('Open JEV accepts at most eight choices');
    }
    const state = openJevState(request.state);
    if (!state.trim() || state.length > 20_000) {
      throw new KernelJudgeError('Open JEV state must contain between 1 and 20000 characters');
    }
    if (request.instructions.length > 2_000) {
      throw new KernelJudgeError('Open JEV question exceeds 2000 characters');
    }
    const options = choiceLabels.map((id) => {
      if (id.length > 100) throw new KernelJudgeError('Open JEV choice id exceeds 100 characters');
      const description = openJevState(request.choices[id]);
      if (!description.trim() || description.length > 2_000) {
        throw new KernelJudgeError('Open JEV choice description must contain between 1 and 2000 characters');
      }
      return { id, description };
    });
    const started = Date.now();
    let response: Response;
    try {
      response = await this.fetcher(`${this.baseUrl}/decide`, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({
          state,
          questions: [{ id: 'judge', type: 'choice', question: request.instructions, options }],
        }),
        signal: AbortSignal.timeout(this.timeoutMs),
      });
    } catch {
      throw new KernelJudgeError('Open JEV request failed');
    }
    if (!response.ok) throw new KernelJudgeError(`Open JEV returned HTTP ${response.status}`);
    let wire: OpenJevWireResponse;
    try {
      wire = await response.json() as OpenJevWireResponse;
    } catch {
      throw new KernelJudgeError('Open JEV returned invalid JSON');
    }
    if (!Array.isArray(wire.results)) throw new KernelJudgeError('Open JEV response omitted results');
    const answer = wire.results.find((candidate) => object(candidate)?.id === 'judge') as OpenJevWireResult | undefined;
    if (!answer || answer.type !== 'choice' || typeof answer.choice !== 'string') {
      throw new KernelJudgeError('Open JEV response omitted a choice result');
    }
    const rawProbabilities = object(answer.probabilities);
    if (!rawProbabilities) throw new KernelJudgeError('Open JEV response omitted probabilities');
    const probabilities = Object.fromEntries(
      Object.entries(rawProbabilities).map(([label, probability]) => {
        if (typeof probability !== 'number') throw new KernelJudgeError('Open JEV returned a non-numeric probability');
        return [label, probability];
      }),
    ) as Record<TChoice, number>;
    if (!(answer.choice in probabilities)) {
      throw new KernelJudgeError('Open JEV omitted the selected-label probability');
    }
    const model = typeof wire.model_revision === 'string' && wire.model_revision.trim()
      ? wire.model_revision
      : typeof wire.artifact_sha256 === 'string' && wire.artifact_sha256.trim()
        ? wire.artifact_sha256
        : 'openjev-local';
    const receipt: KernelJudgeReceipt<TChoice> = {
      ...receiptBase(request),
      choice: answer.choice as TChoice,
      confidence: probabilities[answer.choice as TChoice],
      probabilities,
      provider: this.provider,
      model,
      latencyMs: Date.now() - started,
      fallback: false,
    };
    validateKernelJudgeReceipt(receipt, request);
    return receipt;
  }
}

/**
 * Provider chain. Open JEV is optional; pinned fallback is always appended so
 * an unavailable classifier cannot turn a bounded kernel decision into a text
 * generation loop.
 */
export class KernelJudgeClient implements KernelJudge {
  private readonly adapters: readonly KernelJudgeAdapter[];

  constructor(adapters: readonly KernelJudgeAdapter[]) {
    // Keep the fail-closed cheap path an invariant of the client itself, not
    // merely of `fromEnv()`. Tests and future provider wiring may compose an
    // adapter chain directly; none may accidentally turn this primitive into
    // an Open-JEV-only dependency.
    this.adapters = adapters.some((adapter) => adapter.provider === 'pinned')
      ? [...adapters]
      : [...adapters, new PinnedKernelJudgeAdapter()];
  }

  static fromEnv(env: NodeJS.ProcessEnv = process.env): KernelJudgeClient {
    const configured = env.HSM_EXECUTOR_JUDGE_PROVIDER_ORDER
      ?.split(',')
      .map((provider) => provider.trim().toLowerCase())
      .filter(Boolean);
    const order = configured && configured.length > 0
      ? configured
      : env.OPENJEV_BASE_URL?.trim() ? ['openjev', 'pinned'] : ['pinned'];
    const adapters: KernelJudgeAdapter[] = [];
    for (const provider of order) {
      if (provider === 'openjev' || provider === 'jev') {
        const baseUrl = env.OPENJEV_BASE_URL?.trim();
        if (!baseUrl) continue;
        try {
          adapters.push(new OpenJevKernelJudgeAdapter(baseUrl, boundedTimeout(env.HSM_EXECUTOR_JUDGE_TIMEOUT_MS)));
        } catch {
          // A malformed optional provider must not remove the host-owned fallback.
        }
      } else if (provider === 'pinned') {
        adapters.push(new PinnedKernelJudgeAdapter());
      }
    }
    if (!adapters.some((adapter) => adapter.provider === 'pinned')) {
      adapters.push(new PinnedKernelJudgeAdapter());
    }
    return new KernelJudgeClient(adapters);
  }

  async judge<TChoice extends string>(
    request: KernelJudgeRequest<TChoice>,
  ): Promise<KernelJudgeReceipt<TChoice>> {
    validateRequest(request);
    let failed = 0;
    for (const adapter of this.adapters) {
      try {
        const receipt = await adapter.judge(request);
        validateKernelJudgeReceipt(receipt, request);
        return receipt;
      } catch {
        failed += 1;
      }
    }
    throw new KernelJudgeError(`all ${failed} judge adapters failed`);
  }
}

function boundedTimeout(raw: string | undefined): number {
  if (raw === undefined || raw.trim() === '') return 2_000;
  const parsed = Number(raw);
  return Number.isSafeInteger(parsed) && parsed >= 100 && parsed <= 10_000 ? parsed : 2_000;
}

export type KernelKind = 'javascript' | 'python';

export interface KernelStopObservation {
  kernel: KernelKind;
  reasonCode: 'host_eof' | 'host_failure' | 'protocol_failure';
  exitCode?: number | null;
  signal?: string | null;
}

/**
 * The host, not the judge, chooses this route. A classifier may provide useful
 * diagnostic evidence but cannot prove completion after an unconfirmed stop.
 */
export type KernelRecoveryRoute = 'reconciliation_required';

export interface KernelStopClassification {
  schema: typeof KERNEL_STOP_CLASSIFICATION_SCHEMA;
  observation: KernelStopObservation;
  recoveryRoute: KernelRecoveryRoute;
  judge: KernelJudgeReceipt<'completed' | 'unexpected_stop'>;
}

/** Classify an unconfirmed kernel stop and preserve the fail-closed route. */
export async function classifyUnexpectedKernelStop(
  judge: KernelJudge,
  observation: KernelStopObservation,
): Promise<KernelStopClassification> {
  const receipt = await judge.judge<'completed' | 'unexpected_stop'>({
    state: observation,
    instructions: 'Classify this kernel terminal observation. It is advisory evidence only and cannot prove an external effect completed.',
    choices: {
      completed: 'The kernel emitted sufficient terminal evidence before it stopped.',
      unexpected_stop: 'The kernel ended without sufficient terminal evidence for the active operation.',
    },
    fallback: {
      choice: 'unexpected_stop',
      reasonCode: 'unconfirmed_kernel_stop',
    },
  });
  return {
    schema: KERNEL_STOP_CLASSIFICATION_SCHEMA,
    observation: { ...observation },
    recoveryRoute: 'reconciliation_required',
    judge: receipt,
  };
}

export interface KernelGateDecision {
  /** Advisory only: authoritative policy still owns capability admission. */
  advisory: true;
  disposition: 'allow' | 'deny';
  probability: number;
  judge: KernelJudgeReceipt<'allow' | 'deny'>;
}

/**
 * Typed binary judge helper for cheap routing/gating loops. It intentionally
 * returns a receipt instead of executing anything, so the harness remains the
 * authority for allow/prompt/deny policy and side effects.
 */
export async function judgeAllowDeny(
  judge: KernelJudge,
  state: unknown,
  instructions: string,
  fallback: KernelJudgeFallback<'allow' | 'deny'>,
): Promise<KernelGateDecision> {
  const receipt = await judge.judge({
    state,
    instructions,
    choices: {
      allow: 'The bounded request satisfies the caller-supplied advisory criteria.',
      deny: 'The bounded request does not satisfy the caller-supplied advisory criteria.',
    },
    fallback,
  });
  return {
    advisory: true,
    disposition: receipt.choice,
    probability: receipt.probabilities[receipt.choice],
    judge: receipt,
  };
}
