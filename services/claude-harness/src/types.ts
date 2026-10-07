// ─── Request/Response ───────────────────────────────────────────────────────

/** `company` = any model via hsm_console execute-worker; `claude` = Claude Code CLI. */
export type HarnessDriver = 'company' | 'claude';

export type JsonPrimitive = string | number | boolean | null;
export type JsonValue =
  | JsonPrimitive
  | readonly JsonValue[]
  | { readonly [key: string]: JsonValue };

/** Immutable host-selected model identity carried through every execution seam. */
export interface HostModelBinding {
  readonly schema: 'hsm.company_os.host_model_binding.v1';
  readonly effective_model: string;
  readonly model: string;
  readonly provider: string;
  readonly source: 'codex_host' | 'claude_host' | 'zeron_selected' | 'company_adopted_fallback';
  readonly attestation: {
    readonly authority: string;
    readonly reference: string;
  };
  readonly fallback_policy: 'deny' | 'company_adopted';
  readonly fallback_reason?: string;
  readonly requested_model?: string | null;
  readonly metadata?: { readonly [key: string]: JsonValue };
}

export interface RunRequest {
  task_id: string;
  prompt: string;
  /** `company` (default): model-agnostic execute-worker. `claude`: Claude Code CLI. */
  driver?: HarnessDriver;
  company_id?: string;
  skill_slug?: string;
  worker_backend?: string;
  worker_lane?: string;
  run_id?: string;
  /** Working directory for the claude subprocess (defaults to cwd of this process). */
  cwd?: string;
  /** Maximum agent turns (forwarded as --max-turns). */
  max_turns?: number;
  /**
   * Claude Code tool names (capitalised: "Read", "Edit", "Bash", ...).
   * If absent or empty, all tools are allowed.
   */
  allowed_tools?: string[];
  /** Extra env vars injected into the subprocess environment. */
  env?: Record<string, string>;
  /** Optional harness resume token from prior waiting interaction/checkpoint. */
  resume_token?: string;
  /** Optional checkpoint id to annotate replay/resume runs. */
  checkpoint_ref?: string;
  /** Model affinity selected by the host; never replaced by harness fallback routing. */
  host_model_binding?: HostModelBinding;
}

// ─── CompletionEvent (mirrors Rust runtime_control::CompletionEvent) ─────────

export interface CompletionEvent {
  event_type: string;
  /** Identifies durable Company OS events so the stream server does not mirror them again. */
  source?: 'company_os';
  /** Durable run identity once the Company OS admission has completed. */
  run_id?: string;
  task_id?: string;
  company_id?: string;
  attempt_id?: string;
  sequence?: number;
  parent_event_id?: string;
  task_key?: string;
  tool_name?: string;
  call_id?: string;
  success: boolean;
  message: string;
  ts_ms: number;
  input?: unknown;
  stream_event?: unknown;
  output_len?: number;
  /** Bounded redacted hsm.company_os.result.v1 projection for operator UIs. */
  structured_data?: JsonValue;
  /** Canonical HarnessV1 state emitted by claude-harness. */
  harness_state?: HarnessState;
  /** Blocking interaction kind when waiting on external input. */
  interaction_kind?: HarnessInteractionKind;
  /** Opaque token used for resume / elicitation callbacks. */
  resume_token?: string;
  /** Checkpoint reference id for persisted snapshots. */
  checkpoint_ref?: string;
  /** Structured interaction payload (approval/elicitation/tool metadata). */
  interaction?: Record<string, unknown>;
  /** Provider-neutral action request; the v2 bridge emits a secret-safe projection. */
  requires_action?: JsonValue;
  retry?: JsonValue;
  compaction?: JsonValue;
  hooks?: JsonValue;
  task_progress?: JsonValue;
  context?: JsonValue;
  permission?: JsonValue;
  mcp?: JsonValue;
  /** Immutable host model affinity associated with this execution event. */
  host_model_binding?: HostModelBinding;
  provider?: string;
  model?: string;
  requested_model?: string;
  effective_model?: string;
  model_source?: string;
  fallback_reason?: string;
  usage?: {
    prompt_tokens?: number;
    completion_tokens?: number;
    total_tokens?: number;
  };
  cost_usd?: number;
}

/** Provider-neutral rich event envelope; `CompletionEvent` remains the v1 view. */
export interface RuntimeEventV2 {
  readonly schema: 'hsm.company_os.runtime_event.v2';
  readonly event_id: string;
  readonly run_id: string;
  readonly task_id?: string;
  readonly attempt_id?: string;
  readonly sequence: number;
  readonly parent_event_id?: string;
  readonly ts_ms: number;
  readonly provider?: string;
  readonly model?: string;
  readonly requested_model?: string;
  readonly effective_model?: string;
  readonly model_source?: string;
  readonly fallback_reason?: string;
  /** Canonical wire name for the immutable per-turn authority snapshot. */
  readonly host_model_binding?: HostModelBinding;
  /** Compatibility alias accepted when reading pre-v2 envelopes. */
  readonly model_binding?: HostModelBinding;
  readonly event_kind: string;
  readonly status: string;
  readonly usage?: {
    readonly prompt_tokens?: number;
    readonly completion_tokens?: number;
    readonly total_tokens?: number;
  };
  readonly cost_usd?: number;
  readonly retry?: JsonValue;
  readonly compaction?: JsonValue;
  readonly requires_action?: JsonValue;
  readonly hooks?: JsonValue;
  readonly task_progress?: JsonValue;
  readonly context?: JsonValue;
  readonly permission?: JsonValue;
  readonly mcp?: JsonValue;
  readonly payload: JsonValue;
}

export type RuntimeControlOperation =
  | 'interrupt'
  | 'cancel_queued_input'
  | 'permission_response'
  | 'permission_preview'
  | 'set_model'
  | 'inspect_context'
  | 'rewind_preview'
  | 'rewind_apply'
  | 'stop_task'
  | 'mcp_status'
  | 'mcp_reconnect'
  | 'mcp_toggle'
  | 'elicitation_response';

export interface RuntimeControlRequest {
  readonly schema: 'hsm.company_os.runtime_control.v1';
  readonly request_id: string;
  readonly run_id: string;
  readonly operation: RuntimeControlOperation;
  readonly idempotency_key: string;
  readonly principal: {
    readonly subject: string;
    readonly authority: string;
    readonly capability: string;
  };
  readonly authentication: {
    readonly scheme: string;
    readonly key_id: string;
    readonly proof: string;
    readonly request_digest: string;
    readonly issued_at_ms: number;
    readonly expires_at_ms: number;
  };
  readonly payload: JsonValue;
}

export interface RuntimeControlResponse {
  readonly schema: 'hsm.company_os.runtime_control.v1';
  readonly request_id: string;
  readonly run_id: string;
  readonly accepted: boolean;
  readonly status: string;
  readonly error_code?: string;
  readonly capability: string;
  readonly receipt_event_id?: string;
  readonly payload: JsonValue;
}

export type HarnessState =
  | 'queued'
  | 'running'
  | 'waiting_tool'
  | 'waiting_elicitation'
  | 'waiting_approval'
  | 'paused'
  | 'checkpointed'
  | 'resuming'
  | 'completed'
  | 'cancelled'
  | 'failed';

export type HarnessInteractionKind =
  | 'tool_call'
  | 'elicitation'
  | 'approval'
  | 'operator_input'
  | 'subagent_task';

// ─── Ax (DSPy-style typed) runner request shapes ────────────────────────────
// Signatures→Interface, LMs→Inference, Modules→call graph, Adapters→rendering, Optimizers→evals.
// See docs/company-os/ax-harness-evolution-stack.md §0.

/** Single typed agent turn through Ax. Produces a CompletionEvent stream. */
export interface AxRunRequest {
  task_id: string;
  company_id?: string;
  run_id?: string;
  /** Free-form task description the typed signature consumes as `task`. */
  task: string;
  /** Immutable host/company authority; Ax never selects a process-global model. */
  host_model_binding: HostModelBinding;
  /** Compatibility assertion; the immutable host binding is authoritative. */
  provider?: string;
  /** API key (default `HSM_AX_API_KEY` or `ANTHROPIC_API_KEY`). */
  api_key?: string;
  /** Compatibility assertion; the immutable host binding is authoritative. */
  model?: string;
  /** Ollama base URL when provider is `ollama`. */
  url?: string;
}

/** Demo-turn typed output: the Gate-relevant fields the harness emits. */
export interface AxTurnOutput {
  answer: string;
  confidence: number;
  /** Explicit Gate signal: `approve` = safe-to-ship, `block` = needs review. */
  ship: 'approve' | 'block';
}

/** One labeled example for AxGEPA optimization. */
export interface AxTrainExample {
  task: string;
  expected_ship: 'approve' | 'block';
}

/** Run AxGEPA over the demo signature against a labeled trainset. */
export interface AxOptimizeRequest {
  task_id: string;
  company_id?: string;
  run_id?: string;
  trainset: AxTrainExample[];
  /** Immutable host/company authority used by both student and teacher. */
  host_model_binding: HostModelBinding;
  num_trials?: number;
  /** Compatibility assertion for both student and teacher; binding wins. */
  provider?: string;
  api_key?: string;
  model?: string;
}

// ─── Claude -p --output-format stream-json NDJSON types ─────────────────────

export type ClaudeStreamLine =
  | SystemInitMessage
  | AssistantMessage
  | UserMessage
  | StreamEventMessage
  | ResultSuccessMessage
  | ResultErrorMessage;

export interface SystemInitMessage {
  type: 'system';
  subtype: 'init';
  tools: string[];
  model: string;
  cwd: string;
  session_id: string;
}

export interface TextBlock {
  type: 'text';
  text: string;
}

export interface ToolUseBlock {
  type: 'tool_use';
  id: string;
  name: string;
  input: Record<string, unknown>;
}

export interface ThinkingBlock {
  type: 'thinking';
  thinking: string;
}

export type ContentBlock = TextBlock | ToolUseBlock | ThinkingBlock;

export interface AssistantMessage {
  type: 'assistant';
  message: {
    role: 'assistant';
    content: ContentBlock[];
  };
  session_id?: string;
}

export interface ToolResultBlock {
  type: 'tool_result';
  tool_use_id: string;
  content: Array<{ type: 'text'; text: string }> | string;
  is_error?: boolean;
}

export interface UserMessage {
  type: 'user';
  message: {
    role: 'user';
    content: ToolResultBlock[];
  };
  session_id?: string;
}

export interface StreamEventMessage {
  type: 'stream_event';
  event: unknown;
  parent_tool_use_id?: string | null;
}

export interface ResultSuccessMessage {
  type: 'result';
  subtype: 'success';
  result: string;
  duration_ms: number;
  duration_api_ms: number;
  num_turns: number;
  total_cost_usd: number;
  session_id: string;
  is_error: boolean;
  usage?: { input_tokens?: number; output_tokens?: number; prompt_tokens?: number; completion_tokens?: number; total_tokens?: number };
}

export interface ResultErrorMessage {
  type: 'result';
  subtype:
    | 'error_during_execution'
    | 'error_max_turns'
    | 'error_max_budget_usd'
    | 'error_max_structured_output_retries';
  errors: string[];
  duration_ms: number;
  num_turns: number;
  total_cost_usd: number;
  session_id: string;
  is_error: boolean;
  usage?: { input_tokens?: number; output_tokens?: number; prompt_tokens?: number; completion_tokens?: number; total_tokens?: number };
}
