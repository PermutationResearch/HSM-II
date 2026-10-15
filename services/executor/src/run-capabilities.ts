import { createHash } from 'node:crypto';
import { realpathSync, statSync } from 'node:fs';
import { normalizeExecutorToolResult, type ExecutorToolResultPayload } from './mcp-response.js';
import type { ExecuteRequest } from './types.js';

const MAX_RUN_CAPABILITIES = 1_024;
const MAX_TTL_MS = 65 * 60 * 1_000;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

// The host reader (`ingest_vendor_mcp_evidence`) applies the same bounds; the
// journal stops accepting records rather than truncating silently.
const MAX_EVIDENCE_RECORDS = 512;
const MAX_EVIDENCE_RECORD_BYTES = 256 * 1024;
const MAX_EVIDENCE_TOTAL_BYTES = 1024 * 1024;

export const VENDOR_MCP_EVIDENCE_SCHEMA = 'hsm.vendor_mcp_evidence.v2';
export const RUN_EVIDENCE_SCHEMA = 'hsm.executor_run_evidence.v1';

/**
 * Evidence for one run, written only by the executor. The model-facing process
 * holds the run token, so it can call `/execute`, but it has no route that
 * writes, edits, or removes these records.
 */
class RunEvidenceJournal {
  readonly records: unknown[] = [];
  private bytes = 0;
  private inFlight = 0;
  private incomplete = false;

  begin(): void {
    this.inFlight += 1;
  }

  /** An admitted execution ended without a result, so the journal cannot be complete. */
  abandon(): void {
    this.inFlight -= 1;
    this.incomplete = true;
  }

  finish(record: unknown): void {
    this.inFlight -= 1;
    const size = Buffer.byteLength(JSON.stringify(record));
    if (
      this.records.length >= MAX_EVIDENCE_RECORDS ||
      size > MAX_EVIDENCE_RECORD_BYTES ||
      this.bytes + size > MAX_EVIDENCE_TOTAL_BYTES
    ) {
      this.incomplete = true;
      return;
    }
    this.bytes += size;
    this.records.push(record);
  }

  /** Complete only when nothing was dropped and no execution is still running. */
  complete(): boolean {
    return !this.incomplete && this.inFlight === 0;
  }
}

export interface RunCapability {
  companyId: string;
  runId: string;
  taskId: string;
  attemptId: string;
  workspaceRoot: string;
  expiresAtMs: number;
  evidence: RunEvidenceJournal;
}

export interface RunEvidence {
  schema: typeof RUN_EVIDENCE_SCHEMA;
  complete: boolean;
  records: unknown[];
}

/** The run bearer grants one bounded execution shape; request fields cannot widen it. */
export function runScopedExecuteRequest(
  request: unknown,
  capability: RunCapability,
): ExecuteRequest {
  if (typeof request !== 'object' || request === null || Array.isArray(request) ||
      typeof (request as Record<string, unknown>).code !== 'string' ||
      Object.keys(request).some((key) => key !== 'code')) {
    throw new Error('run execution accepts code only');
  }
  return {
    code: (request as { code: string }).code,
    cwd: capability.workspaceRoot,
    timeout: 30_000,
    allowInteraction: false,
  };
}

/**
 * Build the record the host ingests from the result exactly as the HTTP client
 * receives it. Identity comes from the host's registration, never the caller;
 * worker-authored output is excluded.
 */
export function runEvidenceRecord(
  capability: RunCapability,
  result: ExecutorToolResultPayload,
): Record<string, unknown> {
  const normalized = normalizeExecutorToolResult(result);
  return {
    schema: VENDOR_MCP_EVIDENCE_SCHEMA,
    company_id: capability.companyId,
    task_id: capability.taskId,
    run_id: capability.runId,
    attempt_id: capability.attemptId,
    mcp_tool: 'execute',
    status: normalized.status,
    execution_id: normalized.executionId,
    execution_evidence: normalized.executionEvidence,
    tool_results: normalized.toolResults,
    sandbox: normalized.sandbox ?? null,
    terminal: normalized.terminal ?? null,
  };
}

export class RunCapabilityRegistry {
  private readonly entries = new Map<string, RunCapability>();

  constructor(private readonly now: () => number = Date.now) {}

  register(input: {
    token: string;
    companyId: string;
    runId: string;
    taskId: string;
    attemptId: string;
    workspaceRoot: string;
    ttlMs?: number;
  }): void {
    this.sweep();
    if (this.entries.size >= MAX_RUN_CAPABILITIES) throw new Error('run capability limit reached');
    if (!/^[0-9a-f]{64}$/i.test(input.token)) throw new Error('run token must be 256-bit hex');
    if (![input.companyId, input.runId, input.taskId, input.attemptId].every((id) => UUID.test(id))) {
      throw new Error('run identity is invalid');
    }
    if (!Number.isSafeInteger(input.ttlMs ?? MAX_TTL_MS) ||
        (input.ttlMs ?? MAX_TTL_MS) < 1 || (input.ttlMs ?? MAX_TTL_MS) > MAX_TTL_MS) {
      throw new Error('run capability lifetime is invalid');
    }
    const root = realpathSync(input.workspaceRoot);
    if (root === '/' || !statSync(root).isDirectory()) throw new Error('run workspace root is invalid');
    const digest = tokenDigest(input.token);
    if (this.entries.has(digest)) throw new Error('run token is already registered');
    this.entries.set(digest, {
      companyId: input.companyId,
      runId: input.runId,
      taskId: input.taskId,
      attemptId: input.attemptId,
      workspaceRoot: root,
      expiresAtMs: this.now() + (input.ttlMs ?? MAX_TTL_MS),
      evidence: new RunEvidenceJournal(),
    });
  }

  authorize(authorization: string | undefined): RunCapability | undefined {
    this.sweep();
    if (!authorization?.startsWith('Bearer ')) return undefined;
    const token = authorization.slice('Bearer '.length);
    if (!/^[0-9a-f]{64}$/i.test(token)) return undefined;
    return this.entries.get(tokenDigest(token));
  }

  /**
   * Seal the run and hand its evidence to the host. The token stops working
   * immediately; an execution still in flight marks the evidence incomplete.
   * Returns undefined for an unknown, expired, or already-closed token.
   */
  close(token: string): RunEvidence | undefined {
    this.sweep();
    const digest = tokenDigest(token);
    const entry = this.entries.get(digest);
    if (!entry) return undefined;
    this.entries.delete(digest);
    return {
      schema: RUN_EVIDENCE_SCHEMA,
      complete: entry.evidence.complete(),
      records: [...entry.evidence.records],
    };
  }

  revoke(token: string): void {
    this.entries.delete(tokenDigest(token));
  }

  private sweep(): void {
    const now = this.now();
    for (const [digest, entry] of this.entries) {
      if (entry.expiresAtMs <= now) this.entries.delete(digest);
    }
  }
}

function tokenDigest(token: string): string {
  return createHash('sha256').update(token).digest('hex');
}

export const runCapabilities = new RunCapabilityRegistry();
