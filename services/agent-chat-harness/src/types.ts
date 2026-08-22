// ─── Request / session (parity with services/claude-harness/src/types.ts layout) ───

export type HostModelBindingSource =
  | 'codex_host'
  | 'claude_host'
  | 'zeron_selected'
  | 'company_adopted_fallback';

export type HostModelFallbackPolicy = 'deny' | 'company_adopted';

/** Immutable host authority captured once for this AgentChat run. */
export interface HostModelBinding {
  readonly schema: 'hsm.company_os.host_model_binding.v1';
  readonly provider: string;
  /** Historical requested model identity; for host selections it equals effective_model. */
  readonly model: string;
  readonly effective_model: string;
  readonly source: HostModelBindingSource;
  readonly attestation: {
    readonly authority: string;
    readonly reference: string;
  };
  readonly fallback_policy: HostModelFallbackPolicy;
  readonly fallback_reason?: string;
  readonly requested_model?: string | null;
}

/** Operator note — matches `AgentChatRequestBody` in `agent-chat-stream-server.ts`. */
export type StigNote = { at: string; actor: string; text: string };

/**
 * POST `/run` JSON body — drives **`POST {NEXT}/api/agent-chat-reply/stream`** (same contract as the UI).
 * Named like claude-harness `RunRequest` for cross-harness familiarity; fields differ (no `cwd` / `prompt`).
 */
export interface AgentChatRunRequest {
  /** Session key for JSON under `HSM_AGENT_CHAT_HARNESS_SESSION_DIR` (like `task_id` in claude-harness). */
  run_id: string;
  /** Company Console origin; default `HSM_COMPANY_CONSOLE_URL` / `http://127.0.0.1:3050`. */
  web_base_url?: string;
  company_id: string;
  task_id: string;
  persona: string;
  /** Latest operator message; merged with `notes` via runner rules. */
  message?: string;
  /** Full thread; if omitted, `message` becomes the only operator turn. */
  notes?: StigNote[];
  title?: string;
  role?: string;
  /** When true, matches meta-harness `forceWorkerDispatch` (worker telemetry in NDJSON). */
  force_worker_dispatch?: boolean;
  /** Required host-selected authority; unattended callers must send an adopted fallback. */
  host_model_binding: HostModelBinding;
  /** Stream abort timeout (default from `HSM_AGENT_CHAT_HARNESS_TIMEOUT_MS`). */
  timeout_ms?: number;
}

/** @alias AgentChatRunRequest */
export type RunRequest = AgentChatRunRequest;

// ─── Console NDJSON line types (/api/agent-chat-reply/stream output) ──────────
// Mirrors `evaluate_turn.py` `score_turn()` type handling. Keep in sync.

export type ConsolePhaseEvent = {
  type: 'phase';
  phase: string;
  [k: string]: unknown;
};

export type ConsoleRuntimeEvent = {
  type: 'runtime';
  /** CompletionEvent from Rust runtime_control.rs (same shape as claude-harness `CompletionEvent`). */
  payload: {
    event_type?: string;
    task_key?: string;
    tool_name?: string;
    call_id?: string;
    success?: boolean;
    message?: string;
    ts_ms?: number;
    [k: string]: unknown;
  };
};

export type ConsoleRuntimeRawEvent = {
  type: 'runtime_raw';
  text: string;
};

export type ConsoleUsageEvent = {
  type: 'usage';
  provider?: string;
  model?: string;
  requested_model?: string | null;
  effective_model?: string;
  model_source?: string;
  fallback_reason?: string;
  host_model_binding?: HostModelBinding;
  prompt_tokens?: number;
  completion_tokens?: number;
  total_tokens?: number;
  cost_usd?: number | null;
  [k: string]: unknown;
};

export type ConsoleStreamEvent = {
  type: 'stream_event';
  event: {
    type?: string;
    delta?: { type?: string; text?: string; [k: string]: unknown };
    [k: string]: unknown;
  };
};

export type ConsoleDoneEvent = {
  type: 'done';
  reply?: string;
  ok?: boolean;
  finalized?: boolean;
  run_summary?: string;
  [k: string]: unknown;
};

export type ConsoleFinalAnswerEvent = {
  type: 'final_answer';
  payload?: {
    message?: string | boolean;
    [k: string]: unknown;
  };
};

export type ConsoleErrorEvent = {
  type: 'error';
  message: string;
};

export type ConsoleSubAgentSpawnedEvent = {
  type: 'sub_agent_spawned';
  [k: string]: unknown;
};

export type ConsoleRawEvent = {
  type: 'raw';
  text: string;
};

/**
 * Discriminated union of every NDJSON line the Console `/api/agent-chat-reply/stream`
 * endpoint can emit. Unknown `type` values fall through to `ConsoleRawEvent`.
 */
export type ConsoleNdjsonLine =
  | ConsolePhaseEvent
  | ConsoleRuntimeEvent
  | ConsoleRuntimeRawEvent
  | ConsoleUsageEvent
  | ConsoleStreamEvent
  | ConsoleDoneEvent
  | ConsoleFinalAnswerEvent
  | ConsoleErrorEvent
  | ConsoleSubAgentSpawnedEvent
  | ConsoleRawEvent;

// ─── Turn summary ─────────────────────────────────────────────────────────────

/**
 * Derived metrics from a completed Console NDJSON stream — TypeScript port of
 * `evaluate_turn.py:score_turn()`. Attached to `AgentChatSessionRecord.summary`.
 */
export interface AgentChatTurnSummary {
  /** True if `finalize_response` tool fired or `done.finalized` was set. */
  finalized: boolean;
  /** True if any `type:"error"` line was present. */
  error: boolean;
  /** Total tool invocations (deduped by call_id using tool_start + tool_complete). */
  tool_count: number;
  /** Number of `loop_iteration` runtime events observed. */
  loop_iters: number;
  /** Ordered list of `phase` values seen. */
  phase_sequence: string[];
  /** Concatenated assistant text (streamed text_delta + done.reply + final_answer). */
  last_text: string;
  /** Composite quality score 0–1 (mirrors evaluate_turn.py scoring). */
  score: number;
}

// ─── Session record ───────────────────────────────────────────────────────────

/**
 * Persisted session — analogous to claude-harness `SessionHistoryRecord` (raw lines + metadata).
 * Upstream lines are **Console NDJSON** (`phase`, `runtime`, `done`, …), not `CompletionEvent`.
 */
export interface AgentChatSessionRecord {
  run_id: string;
  web_base_url: string;
  company_id: string;
  task_id: string;
  persona: string;
  /** Exact immutable authority sent to the Console; never recomputed on replay. */
  host_model_binding: HostModelBinding;
  updated_at: string;
  /** Wall-clock duration of the streaming fetch in milliseconds. */
  elapsed_ms: number;
  /** NDJSON lines from `/api/agent-chat-reply/stream` (stringified JSON per line). */
  raw_lines: string[];
  fetch_error?: string;
  /** Derived turn metrics — populated after stream ends. */
  summary?: AgentChatTurnSummary;
  /** Receipt projection kept with the harness session for replay/accounting. */
  run_receipt?: AgentChatRunReceipt;
}

export interface AgentChatRunReceipt {
  readonly schema: 'hsm.company_os.agent_chat_run_receipt.v1';
  readonly host_model_binding: HostModelBinding;
  readonly provider: string;
  readonly requested_model: string | null;
  readonly effective_model: string;
  readonly source: HostModelBindingSource;
  readonly fallback_reason: string | null;
  readonly usage: {
    readonly prompt_tokens: number | null;
    readonly completion_tokens: number | null;
    readonly total_tokens: number | null;
  };
  readonly cost_usd: number | null;
}

/** @alias AgentChatSessionRecord — claude-harness names this shape "session history". */
export type SessionHistoryRecord = AgentChatSessionRecord;
