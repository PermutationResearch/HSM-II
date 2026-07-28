import { randomUUID } from 'node:crypto';
import { ExecutionEvidenceStore } from './execution-evidence.js';
import type { SandboxAttestation } from './kernel-sandbox.js';
import type { ExecuteRequest, ExecuteResult } from './types.js';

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
) {
  return store.finish(boundary.executionId, boundary.token);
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
  try {
    const result = await execute(
      scopedRequest,
      scope.token,
      terminalAbort.signal,
      (sandbox) => store.recordSandbox(executionId, scope.token, sandbox),
    );
    if (result.executionId !== executionId) {
      throw new Error('executor executionId mismatch');
    }
    const evidence = store.finish(executionId, scope.token);
    const {
      toolResults: _sandboxToolResults,
      terminal: _sandboxTerminal,
      sandbox: _sandboxAttestation,
      ...baseResult
    } = result;
    return {
      ...baseResult,
      toolResults: evidence.toolResults,
      ...(evidence.sandbox ? { sandbox: evidence.sandbox } : {}),
      ...(result.status === 'success' && evidence.terminal
        ? { terminal: evidence.terminal }
        : {}),
    };
  } catch (error) {
    store.abort(executionId, scope.token);
    throw error;
  }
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
  try {
    const result = await call(body.tool, body.params, recordSource);
    store.finishToolCall(
      body.executionId,
      body.evidenceToken,
      body.tool,
      source,
      classifyToolCallResult(result),
    );
    return result;
  } catch (error) {
    store.finishToolCall(body.executionId, body.evidenceToken, body.tool, source, false);
    throw error;
  }
}

export function recordTerminalEvidence(
  body: TerminalEvidenceBody,
  store: ExecutionEvidenceStore,
): { ok: true } {
  store.recordTerminal(body.executionId, body.evidenceToken, body.summary);
  return { ok: true };
}
