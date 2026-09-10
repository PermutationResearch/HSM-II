import { randomUUID } from 'node:crypto';
import { ExecutionEvidenceStore } from './execution-evidence.js';
import type { SandboxAttestation } from './kernel-sandbox.js';
import type { ExecuteRequest, ExecuteResult } from './types.js';
import { EXECUTION_EVIDENCE_SCHEMA, declaredExecutionFacts, executionStatus, normalizeExecutionEvidence, type CleanupStatus, type ExecutionFacts } from './execution-outcome.js';
import type { ExecutionEvidence } from './execution-evidence.js';

export interface ToolCallEvidenceBody {
  executionId: string;
  evidenceToken: string;
  tool: string;
  params: unknown;
}

export interface TerminalEvidenceBody {
  executionId: string;
  evidenceToken: string;
  summary: string;
}

export type ScopedExecute = (
  request: ExecuteRequest,
  evidenceToken: string,
  terminalSignal: AbortSignal,
  recordSandbox: (sandbox: SandboxAttestation) => void,
  recordCleanup: (cleanup: 'confirmed' | 'not_required') => void,
) => Promise<ExecuteResult>;

/**
 * A long-lived execution boundary for runtimes whose protocol spans multiple
 * HTTP requests. The evidence token deliberately stays inside the executor;
 * callers receive only the bounded evidence returned by `finish`.
 */
export interface ActiveExecutionBoundary {
  executionId: string;
  token: string;
}

export function beginExecutionBoundary(
  executionId: string,
  store: ExecutionEvidenceStore,
  sandbox?: SandboxAttestation,
): ActiveExecutionBoundary {
  requireSafeExecutionId(executionId);
  return { executionId, token: store.begin(executionId, () => {}, sandbox).token };
}

export function finishExecutionBoundary(
  boundary: ActiveExecutionBoundary,
  store: ExecutionEvidenceStore,
  facts?: Omit<ExecutionFacts, 'schema'>,
) {
  return store.finish(boundary.executionId, boundary.token, facts);
}

export function abortExecutionBoundary(
  boundary: ActiveExecutionBoundary,
  store: ExecutionEvidenceStore,
): void {
  store.abort(boundary.executionId, boundary.token);
}

interface ExecutionBoundaryOptions {
  terminalAbortSupported?: boolean;
}

const EXECUTION_ID_PATTERN = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/;

function requireSafeExecutionId(executionId: string): void {
  if (!EXECUTION_ID_PATTERN.test(executionId)) {
    throw new Error('invalid executionId');
  }
}

export async function runExecutionWithEvidence(
  request: ExecuteRequest,
  execute: ScopedExecute,
  store: ExecutionEvidenceStore,
  options: ExecutionBoundaryOptions = {},
): Promise<ExecuteResult> {
  const executionId = request.executionId ?? `exec-${randomUUID()}`;
  requireSafeExecutionId(executionId);
  const scopedRequest = { ...request, executionId };
  const terminalAbort = new AbortController();
  const scope = store.begin(
    executionId,
    options.terminalAbortSupported === false ? null : () => terminalAbort.abort(),
  );
  let result: ExecuteResult;
  let executionThrew = false;
  let cleanup: CleanupStatus = 'unspecified';
  let cleanupRecorded = false;
  let acceptingCleanup = true;
  try {
    result = await execute(
      scopedRequest,
      scope.token,
      terminalAbort.signal,
      (sandbox) => store.recordSandbox(executionId, scope.token, sandbox),
      (completion) => {
        if (!acceptingCleanup || cleanupRecorded) throw new Error('execution cleanup already sealed or recorded');
        if (completion !== 'confirmed' && completion !== 'not_required') throw new Error('invalid execution cleanup evidence');
        cleanupRecorded = true;
        cleanup = completion;
      },
    );
    if (result.executionId !== executionId) {
      throw new Error('executor executionId mismatch');
    }
  } catch (error) {
    executionThrew = true;
    result = { executionId, status: 'error', error: error instanceof Error ? error.message : String(error) };
  } finally {
    acceptingCleanup = false;
  }
  let evidence: ExecutionEvidence;
  const unknown: ExecutionFacts = { schema: EXECUTION_EVIDENCE_SCHEMA, outcome: { status: 'unknown' }, cleanup: 'unconfirmed', phase: 'finished' };
  try {
    // Backend flags can refute, but never add to, host-owned evidence. Check
    // contradictions before retention so direct HTTP cannot admit a bad resume.
    const flags = result as ExecuteResult & { isError?: unknown; ok?: unknown };
    const facts = normalizeExecutionEvidence({
      schema: EXECUTION_EVIDENCE_SCHEMA,
      outcome: { status: result.status === 'success' ? 'succeeded' : result.status === 'error' && result.exitCode !== -1 ? 'failed' : 'unknown' },
      cleanup, phase: result.status === 'waiting_for_interaction' ? 'waiting' : 'finished',
    }, { status: result.status, error: result.error, isError: flags.isError, ok: flags.ok });
    evidence = executionThrew
      ? store.interrupt(executionId, scope.token, cleanupRecorded ? cleanup : 'unconfirmed')
      : store.finish(executionId, scope.token, facts);
  } catch (error) {
    // Finalization cannot replace the operation/refusal cause or establish no effects.
    if (!result.error) result = { ...result, error: error instanceof Error ? error.message : String(error) };
    try { evidence = store.interrupt(executionId, scope.token, cleanupRecorded ? cleanup : 'unconfirmed'); }
    catch { evidence = { ...unknown, toolResults: [] }; }
  }
  const { schema, outcome, cleanup: observedCleanup, phase } = evidence;
  const executionEvidence = { schema, outcome, cleanup: observedCleanup, phase };
  const { toolResults: _backendTools, terminal: _backendTerminal, sandbox: _backendSandbox,
    executionEvidence: _backendEvidence, ...baseResult } = result;
  const status = executionStatus(executionEvidence);
  return { ...baseResult, executionId, status, executionEvidence, toolResults: evidence.toolResults,
    ...(status === 'error' && !result.error ? { error: 'execution evidence reconciliation required' } : {}),
    ...(evidence.sandbox ? { sandbox: evidence.sandbox } : {}),
    ...(status === 'success' && evidence.terminal ? { terminal: evidence.terminal } : {}),
  };
}

export function classifyToolCallResult(result: unknown): boolean {
  if (typeof result !== 'object' || result === null) return true;
  const outer = result as { isError?: unknown; ok?: unknown; error?: unknown; result?: unknown };
  if (outer.isError === true || outer.ok === false) return false;
  if (outer.error !== undefined && outer.error !== null && outer.error !== false && outer.error !== '') {
    return false;
  }
  if (typeof outer.result === 'object' && outer.result !== null) {
    return (outer.result as { isError?: unknown }).isError !== true;
  }
  return true;
}

export async function recordToolCallWithEvidence(
  body: ToolCallEvidenceBody,
  call: (
    tool: string,
    params: unknown,
    recordSource: (source: string) => void,
  ) => Promise<unknown>,
  store: ExecutionEvidenceStore,
): Promise<unknown> {
  store.beginToolCall(body.executionId, body.evidenceToken, body.tool);
  let source = 'unresolved';
  const recordSource = (resolvedSource: string) => {
    source = resolvedSource;
  };
  const fence = () => {
    try { store.markUncertain(body.executionId, body.evidenceToken); }
    catch { /* A closed scope already rejects continuation; preserve the original error. */ }
  };
  let result: unknown;
  try {
    result = await call(body.tool, body.params, recordSource);
  } catch (error) {
    try { store.finishToolCall(body.executionId, body.evidenceToken, body.tool, source, { status: 'unknown' }); }
    catch { fence(); }
    throw error;
  }
  try {
    const declared = declaredExecutionFacts(result);
    store.finishToolCall(
      body.executionId,
      body.evidenceToken,
      body.tool,
      source,
      declared?.outcome ?? { status: classifyToolCallResult(result) ? 'succeeded' : 'failed' },
      declared?.cleanup ?? 'unspecified',
    );
  } catch (error) {
    // A completed external call with unrecordable evidence is uncertain, not a
    // newly observed provider failure. Do not attempt a second finishToolCall.
    fence();
    throw error;
  }
  return result;
}

export function recordTerminalEvidence(
  body: TerminalEvidenceBody,
  store: ExecutionEvidenceStore,
): { ok: true } {
  store.recordTerminal(body.executionId, body.evidenceToken, body.summary);
  return { ok: true };
}
