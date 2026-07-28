import { randomUUID } from 'node:crypto';
import type { SandboxAttestation } from './kernel-sandbox.js';

export interface ToolResultRecord {
  tool: string;
  source: string;
  success: boolean;
}

export interface TerminalRecord {
  summary: string;
}

export interface ExecutionEvidence {
  toolResults: ToolResultRecord[];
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
  pendingToolCalls: number;
  onTerminal: (() => void) | null;
  sandbox?: SandboxAttestation;
}

interface ExecutionEvidenceLimits {
  maxToolResults?: number;
  maxSummaryChars?: number;
  maxCompleted?: number;
}

const DEFAULT_MAX_TOOL_RESULTS = 128;
const DEFAULT_MAX_SUMMARY_CHARS = 12_000;
const DEFAULT_MAX_COMPLETED = 1_024;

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
  }

  begin(
    executionId: string,
    onTerminal: (() => void) | null = () => {},
    sandbox?: SandboxAttestation,
  ): ExecutionEvidenceScope {
    if (this.active.has(executionId)) {
      throw new Error(`execution evidence already active: ${executionId}`);
    }
    const token = randomUUID();
    this.active.set(executionId, {
      token,
      toolResults: [],
      pendingToolCalls: 0,
      onTerminal,
      ...(sandbox ? { sandbox } : {}),
    });
    return { token };
  }

  beginToolCall(executionId: string, token: string, tool: string): void {
    const evidence = this.requireScope(executionId, token);
    if (!tool.trim() || Array.from(tool).length > 256) {
      throw new Error(`execution evidence invalid tool name: ${executionId}`);
    }
    if (evidence.terminal) {
      throw new Error(`execution evidence already terminal: ${executionId}`);
    }
    if (evidence.toolResults.length + evidence.pendingToolCalls >= this.maxToolResults) {
      throw new Error(`execution evidence tool result limit reached: ${executionId}`);
    }
    evidence.pendingToolCalls += 1;
  }

  finishToolCall(
    executionId: string,
    token: string,
    tool: string,
    source: string,
    success: boolean,
  ): void {
    const evidence = this.requireScope(executionId, token);
    if (evidence.pendingToolCalls <= 0) {
      throw new Error(`execution evidence has no tool call in flight: ${executionId}`);
    }
    if (!source.trim() || Array.from(source).length > 256) {
      throw new Error(`execution evidence invalid source name: ${executionId}`);
    }
    evidence.pendingToolCalls -= 1;
    evidence.toolResults.push({ tool, source, success });
  }

  recordToolResult(
    executionId: string,
    token: string,
    tool: string,
    source: string,
    success: boolean,
  ): void {
    this.beginToolCall(executionId, token, tool);
    this.finishToolCall(executionId, token, tool, source, success);
  }

  recordSandbox(executionId: string, token: string, sandbox: SandboxAttestation): void {
    const evidence = this.requireScope(executionId, token);
    if (evidence.sandbox) {
      throw new Error(`execution evidence sandbox already recorded: ${executionId}`);
    }
    evidence.sandbox = { ...sandbox };
  }

  recordTerminal(executionId: string, token: string, summary: string): void {
    const evidence = this.requireScope(executionId, token);
    if (evidence.terminal) {
      throw new Error(`execution evidence already terminal: ${executionId}`);
    }
    if (evidence.pendingToolCalls > 0) {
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

  finish(executionId: string, token: string): ExecutionEvidence {
    const evidence = this.requireScope(executionId, token);
    if (evidence.pendingToolCalls > 0) {
      throw new Error(`execution evidence tool call still in flight: ${executionId}`);
    }
    this.active.delete(executionId);
    const finished = {
      toolResults: evidence.toolResults.map((result) => ({ ...result })),
      ...(evidence.terminal ? { terminal: { ...evidence.terminal } } : {}),
      ...(evidence.sandbox ? { sandbox: { ...evidence.sandbox } } : {}),
    };
    this.completed.delete(executionId);
    this.completed.set(executionId, finished);
    while (this.completed.size > this.maxCompleted) {
      const oldest = this.completed.keys().next().value as string | undefined;
      if (oldest === undefined) break;
      this.completed.delete(oldest);
    }
    return this.cloneEvidence(finished);
  }

  abort(executionId: string, token: string): void {
    this.requireScope(executionId, token);
    this.active.delete(executionId);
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
      toolResults: evidence.toolResults.map((result) => ({ ...result })),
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
