import { EXECUTION_EVIDENCE_SCHEMA, executionStatus, readExecutionFacts,
  normalizeExecutionEvidence, normalizeToolEvidence, type ExecutionFacts } from './execution-outcome.js';
import type { ExecuteToolResult } from './types.js';

export interface ExecutorToolResultPayload {
  status?: string;
  executionId: string;
  output?: string;
  error?: string;
  interaction?: unknown;
  toolResults?: ExecuteToolResult[];
  executionEvidence?: unknown;
  sandbox?: unknown;
  terminal?: unknown;
}

export async function parseExecutorHttpResponse(
  res: Response,
  maxBytes = 1_048_576,
): Promise<unknown> {
  if (!Number.isSafeInteger(maxBytes) || maxBytes <= 0) throw new Error('invalid executor response byte limit');
  let payload: unknown = {};
  if (res.body) {
    const reader = res.body.getReader();
    const decoder = new TextDecoder();
    let text = '';
    let bytes = 0;
    let reachedEof = false;
    try {
      // Even an exact-limit prefix requires EOF; a following chunk is overflow.
      while (true) {
        const { done, value } = await reader.read();
        if (done) { reachedEof = true; break; }
        if (value.byteLength > maxBytes - bytes) throw new Error(`executor response exceeds ${maxBytes} bytes`);
        bytes += value.byteLength;
        text += decoder.decode(value, { stream: true });
      }
      text += decoder.decode();
      payload = text.trim() ? JSON.parse(text) : {};
    } finally {
      if (!reachedEof) await reader.cancel().catch(() => {});
      reader.releaseLock();
    }
  }
  if (!res.ok) {
    const detail = typeof payload === 'object' && payload !== null
      ? (payload as { error?: unknown }).error
      : undefined;
    const message = typeof detail === 'string' && detail.trim()
      ? detail.trim().slice(0, 1_000)
      : 'request failed';
    throw new Error(`executor HTTP ${res.status}: ${message}`);
  }
  return payload;
}

export function normalizeExecutorToolResult(result: ExecutorToolResultPayload) {
  let executionEvidence: ExecutionFacts = readExecutionFacts(result.executionEvidence) ?? {
    schema: EXECUTION_EVIDENCE_SCHEMA,
    outcome: { status: 'legacy_unverified', reported_success: result.status === 'success' },
    cleanup: 'unspecified', phase: 'finished',
  };
  const rawTools = Array.isArray(result.toolResults) ? result.toolResults : [];
  const toolResults = rawTools.slice(0, 256).map(normalizeToolEvidence);
  executionEvidence = normalizeExecutionEvidence(executionEvidence, { ...result });
  const status = executionStatus(executionEvidence);
  return { executionId: result.executionId, status, executionEvidence, toolResults,
    ...(result.output !== undefined ? { output: result.output } : {}),
    ...(status === 'error' ? { error: result.error ?? 'execution evidence reconciliation required' } : {}),
    ...(status === 'waiting_for_interaction' ? { interaction: result.interaction } : {}),
    ...(result.sandbox !== undefined ? { sandbox: result.sandbox } : {}),
    ...(status === 'success' && result.terminal !== undefined ? { terminal: result.terminal } : {}),
  };
}

export function formatExecutorToolResult(result: ExecutorToolResultPayload) {
  const structuredContent = normalizeExecutorToolResult(result);
  return { text: JSON.stringify(structuredContent), isError: structuredContent.status === 'error', structuredContent };
}
