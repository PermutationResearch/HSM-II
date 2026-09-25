// Code-mode session registry (bead hsm-nanocodex-governed-code-mode-b5l,
// transport-bridge arc).
//
// Owns one sandboxed `CodeModeHost` per session and exposes it over plain
// request/response HTTP, so the Rust `CodeModeDriver` can drive a real
// governed cell without this service needing a WebSocket stack and without
// Rust ever spawning `node` itself (adoption plan §2 forbids a raw-node host
// outside the executor sandbox).
//
// Protocol mapping — the wire format is unchanged NDJSON, one line per call:
//   create()      -> spawn a host under the sandbox hardening lane
//   send(line)    -> write one protocol line to the host's stdin
//   next()        -> the next protocol line from the host, or null at EOF
//   terminate()   -> SIGKILL the host, await close, then drop the session
//
// `next()` resolves as soon as a line is available; the HTTP layer applies its
// own wait budget so a quiet cell returns `pending` instead of holding the
// socket open indefinitely.

import { randomUUID } from 'node:crypto';

import { CodeModeHost, MAX_CODE_MODE_SESSION_MS } from './code-mode-host.js';
import {
  abortExecutionBoundary,
  beginExecutionBoundary,
  finishExecutionBoundary,
  type ActiveExecutionBoundary,
} from './execution-boundary.js';
import { ExecutionEvidenceStore } from './execution-evidence.js';
import {
  readCleanup,
  readOutcome,
  requiresReconciliation,
  toolResult,
  unresolvedToolEvidence,
} from './execution-outcome.js';
import {
  KernelJudgeClient,
  classifyUnexpectedKernelStop,
  type KernelJudge,
  type KernelStopClassification,
} from './kernel-judge.js';
import { validateSandboxUserCode } from './sandbox.js';

/** Idle sessions are reaped so a crashed driver cannot leak host processes. */
const SESSION_IDLE_MS = 10 * 60 * 1000;

interface Session {
  id: string;
  host: CodeModeHost;
  sandbox: CodeModeHost['sandboxAttestation'];
  workspaceRoot: string;
  lastUsed: number;
  createdAt: number;
  /** One host read survives HTTP poll timeouts so a late frame is not lost. */
  pendingRead?: Promise<Buffer | null>;
  execution?: {
    boundary: ActiveExecutionBoundary;
    cellId: number;
    pendingTools: Map<number, string>;
    reconciliationRequired?: boolean;
  };
}

export interface CreatedCodeModeSession {
  sessionId: string;
  sandbox: CodeModeHost['sandboxAttestation'];
  evidenceBoundary: 'per_cell';
}

export interface FinishedCodeModeEvidence {
  executionId: string;
  status: 'finished';
  toolResultCount: number;
  sandbox?: CodeModeHost['sandboxAttestation'];
}

export class CodeModeSessionError extends Error {
  constructor(message: string, readonly stop?: KernelStopClassification) {
    super(message);
    this.name = 'CodeModeSessionError';
  }
}

export class CodeModeSessionRegistry {
  private readonly sessions = new Map<string, Session>();

  constructor(
    private readonly evidence = new ExecutionEvidenceStore(),
    private readonly hostFactory: (workspaceRoot: string) => CodeModeHost =
      (workspaceRoot) => new CodeModeHost({ workspaceRoot }),
    private readonly judge: KernelJudge = KernelJudgeClient.fromEnv(),
  ) {}

  /** Spawns a sandboxed host and returns its session id. */
  async create(workspaceRoot: string): Promise<CreatedCodeModeSession> {
    const id = randomUUID();
    const host = this.hostFactory(workspaceRoot);
    let sandbox: CodeModeHost['sandboxAttestation'];
    try {
      sandbox = await host.ready();
    } catch (error) {
      await host.terminate();
      throw error;
    }
    const now = Date.now();
    this.sessions.set(id, {
      id,
      host,
      sandbox,
      workspaceRoot,
      lastUsed: now,
      createdAt: now,
    });
    return {
      sessionId: id,
      sandbox,
      evidenceBoundary: 'per_cell',
    };
  }

  /** Writes one protocol line to the session's host. */
  send(id: string, message: unknown): void {
    const session = this.require(id);
    if (session.execution?.reconciliationRequired) {
      throw new CodeModeSessionError('legacy code-mode tool evidence: reconciliation required');
    }
    const frame = message as { type?: unknown; cell_id?: unknown; source?: unknown };
    if (frame.type === 'execute') {
      if (session.execution) {
        throw new CodeModeSessionError('a code-mode cell is already active');
      }
      if (!Number.isSafeInteger(frame.cell_id) || Number(frame.cell_id) < 1) {
        throw new CodeModeSessionError('invalid code-mode cell id');
      }
      if (typeof frame.source !== 'string') {
        throw new CodeModeSessionError('code-mode execute source is required');
      }
      try {
        validateSandboxUserCode(frame.source, `code-mode-${frame.cell_id}.js`);
      } catch {
        throw new CodeModeSessionError(
          'sandbox policy rejected code; use injected tools for external effects',
        );
      }
      const executionId = `code-mode:${id}:${frame.cell_id}`;
      // Bind the session's kernel-sandbox attestation to this cell's durable
      // evidence, so the per-cell record shows how the worker was confined.
      const boundary = beginExecutionBoundary(
        executionId,
        this.evidence,
        session.sandbox,
      );
      session.execution = {
        boundary,
        cellId: Number(frame.cell_id),
        pendingTools: new Map(),
      };
      try {
        session.host.sendLine(message);
      } catch (error) {
        abortExecutionBoundary(boundary, this.evidence);
        session.execution = undefined;
        throw error;
      }
      return;
    }
    if (frame.type !== 'tool_result' || !session.execution) {
      throw new CodeModeSessionError(
        'code-mode sessions accept only execute or active-cell tool_result frames',
      );
    }
    const result = message as {
      cell_id?: unknown;
      id?: unknown;
      success?: unknown;
      evidence_schema?: unknown;
      outcome?: unknown;
      cleanup?: unknown;
    };
    if (
      result.cell_id !== session.execution.cellId ||
      !Number.isSafeInteger(result.id) ||
      typeof result.success !== 'boolean'
    ) {
      throw new CodeModeSessionError('invalid active-cell tool_result frame');
    }
    const callId = Number(result.id);
    const tool = session.execution.pendingTools.get(callId);
    if (!tool) {
      throw new CodeModeSessionError('unknown active-cell tool_result id');
    }
    if (result.evidence_schema !== 'hsm.code_mode_tool_result.v2') {
      this.evidence.finishToolCall(
        session.execution.boundary.executionId,
        session.execution.boundary.token,
        tool,
        'rust_governed_registry',
        result.success,
      );
      session.execution.pendingTools.delete(callId);
      session.execution.reconciliationRequired = true;
      throw new CodeModeSessionError('legacy code-mode tool evidence schema: reconciliation required');
    }
    const outcome = readOutcome(result.outcome);
    const cleanup = readCleanup(result.cleanup);
    if (!outcome || !cleanup) {
      this.evidence.finishToolCall(
        session.execution.boundary.executionId,
        session.execution.boundary.token,
        tool,
        'rust_governed_registry',
        { status: 'unknown' },
        'unconfirmed',
      );
      session.execution.pendingTools.delete(callId);
      session.execution.reconciliationRequired = true;
      throw new CodeModeSessionError('invalid typed code-mode tool evidence: reconciliation required');
    }
    const typed = toolResult(tool, 'rust_governed_registry', outcome, cleanup);
    if (typed.success !== result.success) {
      this.evidence.finishToolCall(
        session.execution.boundary.executionId,
        session.execution.boundary.token,
        tool,
        'rust_governed_registry',
        { status: 'unknown' },
        'unconfirmed',
      );
      session.execution.pendingTools.delete(callId);
      session.execution.reconciliationRequired = true;
      throw new CodeModeSessionError('contradictory typed code-mode tool evidence: reconciliation required');
    }
    this.evidence.finishToolCall(
      session.execution.boundary.executionId,
      session.execution.boundary.token,
      tool,
      'rust_governed_registry',
      outcome,
      cleanup,
    );
    session.execution.pendingTools.delete(callId);
    if (requiresReconciliation(typed) || unresolvedToolEvidence(typed)) {
      session.execution.reconciliationRequired = true;
      throw new CodeModeSessionError('code-mode tool evidence: reconciliation required');
    }
    session.host.sendLine(message);
  }

  /**
   * Waits up to `waitMs` for the host's next protocol line.
   *
   * Returns `{ line }` with the decoded JSON, `{ eof: true }` when the host
   * stream ended, or `{ pending: true }` when the budget elapsed with the cell
   * still quiet — the caller polls again. A protocol error (8 MiB cap, host
   * death) rejects, and the session is dropped so a poisoned host is never
   * reused.
   */
  async next(
    id: string,
    waitMs: number,
  ): Promise<{
    line?: unknown;
    eof?: boolean;
    pending?: boolean;
    evidence?: FinishedCodeModeEvidence;
    stop?: KernelStopClassification;
  }> {
    const session = this.require(id);
    if (session.execution?.reconciliationRequired) {
      throw new CodeModeSessionError('legacy code-mode tool evidence: reconciliation required');
    }
    let timer: NodeJS.Timeout | undefined;
    const pending = new Promise<'pending'>((resolve) => {
      timer = setTimeout(() => resolve('pending'), waitMs);
    });
    try {
      if (!session.pendingRead) {
        session.pendingRead = session.host.nextLine();
      }
      const read = session.pendingRead;
      const outcome = await Promise.race([read, pending]);
      if (outcome === 'pending') return { pending: true };
      if (session.pendingRead === read) session.pendingRead = undefined;
      if (outcome === null) {
        const stop = await this.recordUnexpectedStop(session, 'host_eof');
        if (session.execution) {
          abortExecutionBoundary(session.execution.boundary, this.evidence);
          session.execution = undefined;
        }
        return { eof: true, ...(stop ? { stop } : {}) };
      }
      const line = JSON.parse((outcome as Buffer).toString('utf8')) as {
        type?: unknown;
        id?: unknown;
        name?: unknown;
      };
      if (line.type === 'tool_call') {
        if (
          !session.execution ||
          !Number.isSafeInteger(line.id) ||
          typeof line.name !== 'string' ||
          session.execution.pendingTools.has(Number(line.id))
        ) {
          throw new CodeModeSessionError('invalid code-mode tool_call frame');
        }
        this.evidence.beginToolCall(
          session.execution.boundary.executionId,
          session.execution.boundary.token,
          line.name,
        );
        session.execution.pendingTools.set(Number(line.id), line.name);
      }
      if ((line.type === 'done' || line.type === 'error') && session.execution) {
        const boundary = session.execution.boundary;
        const evidence = finishExecutionBoundary(boundary, this.evidence, {
          outcome: { status: line.type === 'done' ? 'succeeded' : 'failed' },
          cleanup: 'not_required',
          phase: 'finished',
        });
        session.execution = undefined;
        return {
          line,
          evidence: {
            executionId: boundary.executionId,
            status: 'finished',
            toolResultCount: evidence.toolResults.length,
            ...(evidence.sandbox ? { sandbox: evidence.sandbox } : {}),
          },
        };
      }
      return { line };
    } catch (error) {
      const stop = await this.recordUnexpectedStop(session, 'protocol_failure');
      await this.abortSession(id);
      throw new CodeModeSessionError(
        error instanceof Error ? error.message : String(error),
        stop,
      );
    } finally {
      if (timer) clearTimeout(timer);
      session.lastUsed = Date.now();
    }
  }

  /** Kills the host and forgets the session only after confirmed child close. */
  async terminate(id: string): Promise<boolean> {
    const session = this.sessions.get(id);
    if (!session) return false;
    if (!(await session.host.terminate())) return false;
    if (session.execution) {
      abortExecutionBoundary(session.execution.boundary, this.evidence);
      session.execution = undefined;
    }
    this.sessions.delete(id);
    return true;
  }

  /** Reaps sessions idle past the budget; returns how many were killed. */
  async sweepIdle(now = Date.now()): Promise<number> {
    let reaped = 0;
    for (const [id, session] of this.sessions) {
      if (
        now - session.lastUsed > SESSION_IDLE_MS ||
        now - session.createdAt > MAX_CODE_MODE_SESSION_MS
      ) {
        if (await this.abortSession(id)) reaped += 1;
      }
    }
    return reaped;
  }

  size(): number {
    return this.sessions.size;
  }

  private require(id: string): Session {
    const session = this.sessions.get(id);
    if (!session) throw new CodeModeSessionError(`unknown code-mode session: ${id}`);
    if (Date.now() - session.createdAt > MAX_CODE_MODE_SESSION_MS) {
      void this.abortSession(id);
      throw new CodeModeSessionError(`code-mode session exceeded its absolute lease: ${id}`);
    }
    session.lastUsed = Date.now();
    return session;
  }

  private async abortSession(id: string): Promise<boolean> {
    const session = this.sessions.get(id);
    if (!session) return false;
    if (!(await session.host.terminate())) return false;
    if (session.execution) {
      abortExecutionBoundary(session.execution.boundary, this.evidence);
      session.execution = undefined;
    }
    this.sessions.delete(id);
    return true;
  }

  /**
   * A host stop is useful classifier input, but cannot prove execution
   * completion. Record the receipt before sealing the active evidence and let
   * the caller follow the fixed reconciliation route in the receipt.
   */
  private async recordUnexpectedStop(
    session: Session,
    reasonCode: 'host_eof' | 'protocol_failure',
  ): Promise<KernelStopClassification | undefined> {
    const execution = session.execution;
    if (!execution) return undefined;
    try {
      const stop = await classifyUnexpectedKernelStop(this.judge, {
        kernel: 'javascript',
        reasonCode,
      });
      this.evidence.recordJudgeReceipt(
        execution.boundary.executionId,
        execution.boundary.token,
        stop.judge,
      );
      return stop;
    } catch {
      // The active execution remains unknown and is still sealed by the
      // caller. A classifier outage must never block that safety path.
      return undefined;
    }
  }
}

export const codeModeSessions = new CodeModeSessionRegistry();
