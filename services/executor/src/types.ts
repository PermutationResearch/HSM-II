import type { SandboxAttestation } from './kernel-sandbox.js';
import type { CleanupStatus, ExecutionFacts, ToolOutcome } from './execution-outcome.js';

// ─── Execution types ─────────────────────────────────────────────────────────

export interface ExecuteRequest {
  /** TypeScript/JavaScript source code to run in the sandbox. */
  code: string;
  /** Caller-supplied ID; generated if omitted. */
  executionId?: string;
  /** Working directory for the subprocess (defaults to process.cwd()). */
  cwd?: string;
  /** Execution timeout in milliseconds (default 30 000). */
  timeout?: number;
  /** Extra env vars injected into the subprocess. */
  env?: Record<string, string>;
  /** Whether this caller has a durable owner capable of resuming elicitation. */
  allowInteraction?: boolean;
}

export type ExecuteStatus = 'success' | 'error' | 'waiting_for_interaction';

export interface ExecuteToolResult {
  tool: string;
  source: string;
  success: boolean;
  outcome?: ToolOutcome;
  cleanup?: CleanupStatus;
}

export interface ExecuteTerminal {
  summary: string;
}

export interface ExecuteResult {
  /** Host-owned run finality; backend-provided values are not trusted. */
  executionEvidence?: ExecutionFacts;
  status: ExecuteStatus;
  executionId: string;
  /** Combined stdout + stderr on success. */
  output?: string;
  /** Error message on failure. */
  error?: string;
  exitCode?: number;
  /** Populated when status === "waiting_for_interaction". */
  interaction?: ElicitationRequest;
  /** Host-recorded tool outcomes for this execution only. */
  toolResults?: ExecuteToolResult[];
  /** Host-recorded terminal completion; never derived from stdout. */
  terminal?: ExecuteTerminal;
  /** Host-recorded, runtime-confirmed kernel confinement for this execution. */
  sandbox?: SandboxAttestation;
}

// ─── Shell execution (SmolVM-backed) ─────────────────────────────────────────

export interface ShellRunRequest {
  command: string;
  cwd?: string;
  timeoutMs?: number;
  env?: Record<string, string>;
  sessionKey?: string;
  keepAliveMs?: number;
}

export interface ShellRunResult {
  ok: boolean;
  stdout: string;
  stderr: string;
  exitCode: number;
  error?: string;
}

export interface ShellSessionCloseRequest {
  sessionKey: string;
}

export interface ShellSessionCloseResult {
  ok: boolean;
  closed: boolean;
  error?: string;
}

// ─── Elicitation (pause / resume) ────────────────────────────────────────────

export type ElicitMode = 'confirm' | 'form' | 'url';

export interface ElicitationRequest {
  executionId: string;
  mode: ElicitMode;
  message: string;
  /** URL to open in browser (mode === "url"). */
  url?: string;
  /** JSON Schema describing the expected response object (mode === "form"). */
  schema?: Record<string, unknown>;
}

export type ElicitAction = 'accept' | 'decline' | 'cancel';

export interface ElicitationResponse {
  action: ElicitAction;
  /** User-supplied content for form mode, JSON-encoded. */
  content?: unknown;
}

export interface ResumeRequest {
  executionId: string;
  action: ElicitAction;
  /** For form mode: parsed JSON object. */
  content?: unknown;
}

// ─── Sources (MCP / OpenAPI / GraphQL) ───────────────────────────────────────

export type SourceType = 'mcp' | 'openapi' | 'graphql' | 'rest';

export interface ToolSource {
  name: string;
  type: SourceType;
  /** HTTP endpoint or stdio command. */
  endpoint: string;
  description?: string;
  /** Extra headers / auth config. */
  headers?: Record<string, string>;
  enabled?: boolean;
}

export interface ToolDescriptor {
  name: string;
  source: string;
  description: string;
  inputSchema?: Record<string, unknown>;
}

// ─── Per-workspace sidecar registry ──────────────────────────────────────────

export interface SidecarRecord {
  cwd: string;
  port: number;
  baseUrl: string;
  pid: number;
  startedAt: string;
}

export interface SidecarRegistry {
  version: number;
  sidecars: Record<string, SidecarRecord>;
}

// ─── Internal pending execution state ────────────────────────────────────────

export interface PendingExecution {
  executionId: string;
  code: string;
  cwd: string;
  timeout: number;
  env: Record<string, string>;
  /** Stored elicitation request — populated when execution hit tools.elicit() */
  elicitation?: ElicitationRequest;
  /** Pre-filled response for re-run. */
  elicitResponse?: ElicitationResponse;
}
