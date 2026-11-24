import { randomUUID } from "node:crypto";
import type { SandboxAttestation } from "./kernel-sandbox.js";
import type { KernelJudgeReceipt } from "./kernel-judge.js";
import {
  EXECUTION_EVIDENCE_SCHEMA,
  cleanupIsFinal,
  normalizeExecutionEvidence,
  requiresReconciliation,
  unresolvedToolEvidence,
  toolResult,
  type ToolOutcome,
  type CleanupStatus,
  type ToolResultRecord,
  type ExecutionFacts,
} from "./execution-outcome.js";
export type { ToolResultRecord } from "./execution-outcome.js";

export interface TerminalRecord {
  summary: string;
}

export interface ExecutionEvidence extends ExecutionFacts {
  toolResults: ToolResultRecord[];
  /** Advisory bounded-decision receipts recorded by the host during this run. */
  judgeReceipts?: KernelJudgeReceipt[];
  terminal?: TerminalRecord;
  /**
   * The sandbox posture that governed this execution, captured so a durable
   * audit of the evidence (not just a live session response) shows whether and
   * how the worker was confined. Absent only for executions whose caller
   * supplied no attestation.
   */
  sandbox?: SandboxAttestation;
}

export interface ExecutionEvidenceScope {
  token: string;
}

interface ActiveExecutionEvidence extends ExecutionEvidence {
  token: string;
  pendingTools: { tool: string; callId?: number }[];
  judgeReceipts: KernelJudgeReceipt[];
  uncertain: boolean;
  onTerminal: (() => void) | null;
  sandbox?: SandboxAttestation;
}

interface ExecutionEvidenceLimits {
  maxToolResults?: number;
  maxSummaryChars?: number;
  maxCompleted?: number;
}

const DEFAULT_MAX_TOOL_RESULTS = 128;
const MAX_JUDGE_RECEIPTS = 16;
const DEFAULT_MAX_SUMMARY_CHARS = 12_000;
const DEFAULT_MAX_COMPLETED = 1_024;

function needsReconciliationBeforeReuse(evidence: ExecutionEvidence): boolean {
  if (!cleanupIsFinal(evidence.cleanup) || evidence.toolResults.some(unresolvedToolEvidence))
    return true;
  return evidence.phase === "waiting"
    ? evidence.outcome.status !== "unknown"
    : evidence.outcome.status === "unknown" || evidence.outcome.status === "legacy_unverified";
}

export class ExecutionEvidenceStore {
  private readonly active = new Map<string, ActiveExecutionEvidence>();
  private readonly completed = new Map<string, ExecutionEvidence>();
  private readonly maxToolResults: number;
  private readonly maxSummaryChars: number;
  private readonly maxCompleted: number;

  constructor(limits: ExecutionEvidenceLimits = {}) {
    this.maxToolResults = limits.maxToolResults ?? DEFAULT_MAX_TOOL_RESULTS;
    this.maxSummaryChars = limits.maxSummaryChars ?? DEFAULT_MAX_SUMMARY_CHARS;
    this.maxCompleted = limits.maxCompleted ?? DEFAULT_MAX_COMPLETED;
    if (!Number.isSafeInteger(this.maxCompleted) || this.maxCompleted <= 0) {
      throw new Error(
        "invalid execution evidence capacity: maxCompleted must be a positive safe integer",
      );
    }
  }

  begin(
    executionId: string,
    onTerminal: (() => void) | null = () => {},
    sandbox?: SandboxAttestation,
  ): ExecutionEvidenceScope {
    if (this.active.has(executionId)) {
      throw new Error(`execution evidence already active: ${executionId}`);
    }
    const previous = this.completed.get(executionId);
    if (previous && needsReconciliationBeforeReuse(previous)) {
      throw new Error(`execution evidence reconciliation required: ${executionId}`);
    }
    // Reserve one slot for every accepted execution before it can dispatch.
    // All active work may become uncertain concurrently; none of those seals
    // may be evicted to admit more work. This is an in-process fence only.
    const unresolved = [...this.completed.values()].filter(needsReconciliationBeforeReuse).length;
    if (this.active.size + unresolved >= this.maxCompleted) {
      throw new Error(
        "execution evidence capacity exhausted: reconciliation required before new admission",
      );
    }
    const token = randomUUID();
    this.active.set(executionId, {
      token,
      schema: EXECUTION_EVIDENCE_SCHEMA,
      outcome: { status: "unknown" },
      cleanup: "unspecified",
      phase: "finished",
      toolResults: [],
      judgeReceipts: [],
      pendingTools: [],
      uncertain: false,
      onTerminal,
      ...(sandbox ? { sandbox } : {}),
    });
    return { token };
  }

  beginToolCall(executionId: string, token: string, tool: string, callId?: number): void {
    const evidence = this.requireScope(executionId, token);
    if (evidence.uncertain)
      throw new Error(`execution evidence reconciliation required: ${executionId}`);
    if (!tool.trim() || Array.from(tool).length > 256) {
      throw new Error(`execution evidence invalid tool name: ${executionId}`);
    }
    if (evidence.terminal) {
      throw new Error(`execution evidence already terminal: ${executionId}`);
    }
    if (evidence.toolResults.length + evidence.pendingTools.length >= this.maxToolResults) {
      throw new Error(`execution evidence tool result limit reached: ${executionId}`);
    }
    evidence.pendingTools.push({ tool, ...(callId === undefined ? {} : { callId }) });
  }

  finishToolCall(
    executionId: string,
    token: string,
    tool: string,
    source: string,
    outcome: ToolOutcome | boolean,
    cleanup: CleanupStatus = "unspecified",
    callId?: number,
  ): void {
    const evidence = this.requireScope(executionId, token);
    const pendingIndex = evidence.pendingTools.findIndex(
      (pending) => pending.tool === tool && pending.callId === callId,
    );
    if (pendingIndex < 0) {
      throw new Error(`execution evidence has no tool call in flight: ${executionId}`);
    }
    if (!source.trim() || Array.from(source).length > 256) {
      throw new Error(`execution evidence invalid source name: ${executionId}`);
    }
    evidence.pendingTools.splice(pendingIndex, 1);
    const result = toolResult(tool, source, outcome, cleanup, callId);
    evidence.toolResults.push(result);
    evidence.uncertain ||= requiresReconciliation(result);
  }

  recordToolResult(
    executionId: string,
    token: string,
    tool: string,
    source: string,
    outcome: ToolOutcome | boolean,
    cleanup: CleanupStatus = "unspecified",
  ): void {
    this.beginToolCall(executionId, token, tool);
    this.finishToolCall(executionId, token, tool, source, outcome, cleanup);
  }

  recordSandbox(executionId: string, token: string, sandbox: SandboxAttestation): void {
    const evidence = this.requireScope(executionId, token);
    if (evidence.sandbox) {
      throw new Error(`execution evidence sandbox already recorded: ${executionId}`);
    }
    evidence.sandbox = { ...sandbox };
  }

  /**
   * Retains a typed host-side judge receipt as evidence. The receipt remains
   * advisory: it does not alter tool admission, execution outcome, or cleanup.
   */
  recordJudgeReceipt(executionId: string, token: string, receipt: KernelJudgeReceipt): void {
    const evidence = this.requireScope(executionId, token);
    if (evidence.judgeReceipts.length >= MAX_JUDGE_RECEIPTS) {
      throw new Error(`execution evidence judge receipt limit reached: ${executionId}`);
    }
    evidence.judgeReceipts.push(cloneJudgeReceipt(receipt));
  }

  recordTerminal(executionId: string, token: string, summary: string): void {
    const evidence = this.requireScope(executionId, token);
    if (evidence.uncertain)
      throw new Error(`execution evidence reconciliation required: ${executionId}`);
    if (evidence.terminal) {
      throw new Error(`execution evidence already terminal: ${executionId}`);
    }
    if (evidence.pendingTools.length > 0) {
      throw new Error(`execution evidence tool call still in flight: ${executionId}`);
    }
    if (!evidence.onTerminal) {
      throw new Error(`execution evidence host termination is unsupported: ${executionId}`);
    }
    const normalizedSummary = summary.trim();
    if (!normalizedSummary) {
      throw new Error(`execution evidence terminal summary is empty: ${executionId}`);
    }
    if (Array.from(normalizedSummary).length > this.maxSummaryChars) {
      throw new Error(`execution evidence terminal summary exceeds limit: ${executionId}`);
    }
    evidence.terminal = {
      summary: normalizedSummary,
    };
    try {
      evidence.onTerminal();
    } catch (error) {
      delete evidence.terminal;
      throw error;
    }
  }

  finish(
    executionId: string,
    token: string,
    facts?: Omit<ExecutionFacts, "schema">,
  ): ExecutionEvidence {
    const evidence = this.requireScope(executionId, token);
    if (evidence.pendingTools.length > 0) {
      throw new Error(`execution evidence tool call still in flight: ${executionId}`);
    }
    // Explicit run facts cross the governed output boundary. Legacy store-only
    // callers retain their existing continuation policy, not cleanup authority.
    const finalFacts = facts
      ? normalizeExecutionEvidence(
          { schema: EXECUTION_EVIDENCE_SCHEMA, ...facts },
          { toolResults: evidence.toolResults },
        )
      : {
          outcome: { status: "succeeded" as const },
          cleanup: "unspecified" as const,
          phase: "finished" as const,
        };
    this.active.delete(executionId);
    const finished = {
      schema: EXECUTION_EVIDENCE_SCHEMA,
      outcome: evidence.uncertain ? { status: "unknown" as const } : { ...finalFacts.outcome },
      cleanup: finalFacts.cleanup,
      phase: evidence.uncertain ? ("finished" as const) : finalFacts.phase,
      toolResults: evidence.toolResults.map((result) =>
        toolResult(result.tool, result.source, result.outcome, result.cleanup, result.callId),
      ),
      ...(evidence.judgeReceipts.length > 0
        ? { judgeReceipts: evidence.judgeReceipts.map(cloneJudgeReceipt) }
        : {}),
      ...(!evidence.uncertain &&
      finalFacts.outcome.status === "succeeded" &&
      finalFacts.phase === "finished" &&
      evidence.terminal
        ? { terminal: { ...evidence.terminal } }
        : {}),
      ...(evidence.sandbox ? { sandbox: { ...evidence.sandbox } } : {}),
    };
    this.completed.delete(executionId);
    this.completed.set(executionId, finished);
    while (this.completed.size > this.maxCompleted) {
      const oldest = [...this.completed].find(
        ([, retained]) => !needsReconciliationBeforeReuse(retained),
      )?.[0];
      if (oldest === undefined) break;
      this.completed.delete(oldest);
    }
    return this.cloneEvidence(finished);
  }

  abort(executionId: string, token: string): void {
    this.interrupt(executionId, token);
  }

  interrupt(
    executionId: string,
    token: string,
    cleanup: CleanupStatus = "unconfirmed",
  ): ExecutionEvidence {
    const evidence = this.requireScope(executionId, token);
    for (const pending of evidence.pendingTools)
      evidence.toolResults.push(
        toolResult(
          pending.tool,
          "unresolved",
          { status: "unknown" },
          "unconfirmed",
          pending.callId,
        ),
      );
    evidence.pendingTools = [];
    evidence.uncertain = true;
    return this.finish(executionId, token, {
      outcome: { status: "unknown" },
      cleanup,
      phase: "finished",
    });
  }

  markUncertain(executionId: string, token: string): void {
    this.requireScope(executionId, token).uncertain = true;
  }

  authorize(executionId: string, token: string): void {
    this.requireScope(executionId, token);
  }

  isActive(executionId: string): boolean {
    return this.active.has(executionId);
  }

  get(executionId: string): ExecutionEvidence | undefined {
    const evidence = this.completed.get(executionId);
    return evidence ? this.cloneEvidence(evidence) : undefined;
  }

  private cloneEvidence(evidence: ExecutionEvidence): ExecutionEvidence {
    return {
      schema: EXECUTION_EVIDENCE_SCHEMA,
      outcome: { ...evidence.outcome },
      cleanup: evidence.cleanup,
      phase: evidence.phase,
      toolResults: evidence.toolResults.map((result) =>
        toolResult(result.tool, result.source, result.outcome, result.cleanup, result.callId),
      ),
      ...(evidence.judgeReceipts && evidence.judgeReceipts.length > 0
        ? { judgeReceipts: evidence.judgeReceipts.map(cloneJudgeReceipt) }
        : {}),
      ...(evidence.terminal ? { terminal: { ...evidence.terminal } } : {}),
      ...(evidence.sandbox ? { sandbox: { ...evidence.sandbox } } : {}),
    };
  }

  private requireScope(executionId: string, token: string): ActiveExecutionEvidence {
    const evidence = this.active.get(executionId);
    if (!evidence || evidence.token !== token) {
      throw new Error(`invalid execution evidence scope: ${executionId}`);
    }
    return evidence;
  }
}

function cloneJudgeReceipt(receipt: KernelJudgeReceipt): KernelJudgeReceipt {
  return {
    ...receipt,
    probabilities: { ...receipt.probabilities },
  };
}
