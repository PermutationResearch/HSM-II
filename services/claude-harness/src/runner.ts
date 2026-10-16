/**
 * Claude Code harness: stream-json → CompletionEvent (parity with `src/runtime_control.rs`).
 * Persists session JSON (raw lines, events, resume) under `HSM_CLAUDE_HARNESS_SESSION_DIR` for
 * harness resume/debug — not LongMemEval-style ranked memory. For semantic long-horizon recall
 * see `src/eval/runner.rs` (HsmRunner), `src/bin/hsm_longmemeval.rs`, and company memory APIs.
 *
 * Tools vs Rust worker: execute-worker surfaces native Hermes names (list_directory, bash, …).
 * With MCP, Claude uses `execute` to run TS that calls
 * `tools.call(...)` into the executor — same registry as the worker. Evidence gates count `execute`
 * as high-value alongside bash/read/… (see `HIGH_VALUE_WORKER_TOOLS` in agent-chat-server.ts).
 */
import { spawn } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import * as readline from 'node:readline';
import { lstat, readdir, readFile, unlink, writeFile } from 'node:fs/promises';
import { existsSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import type {
  AssistantMessage,
  ClaudeStreamLine,
  CompletionEvent,
  HarnessInteractionKind,
  HarnessState,
  HostModelBinding,
  RunRequest,
  UserMessage,
} from './types.js';
import {
  dialogueTurnId,
  fetchCompanyOsSessionProjection,
  ingestCompanyOsDialogueTurn,
  type CompanyOsSessionProjection,
} from './session_bridge.js';
import { claudeChildEnv } from './child_env.js';

const __filename = fileURLToPath(import.meta.url);
const __dirname = dirname(__filename);

/** Absolute path to the executor MCP server script. */
const EXECUTOR_MCP_SCRIPT = resolve(
  __dirname,
  '../../executor/src/mcp-server.ts',
);

/** Absolute path to tsx in the executor's node_modules. */
const EXECUTOR_TSX_BIN = resolve(
  __dirname,
  '../../executor/node_modules/.bin/tsx',
);

const EXECUTOR_MODE_ALLOWED_TOOLS = new Set(['execute']);

/**
 * Write a temporary MCP config file so claude can discover the executor tools.
 * Returns the temp file path (caller must delete it after the run).
 */
async function writeMcpConfig(executorUrl: string, _taskId: string): Promise<string> {
  const controlToken = process.env['HSM_EXECUTOR_CONTROL_TOKEN']?.trim();
  if (!controlToken) {
    throw new Error('HSM_EXECUTOR_CONTROL_TOKEN is required for executor MCP mode');
  }
  const config = {
    mcpServers: {
      executor: {
        command: EXECUTOR_TSX_BIN,
        args: [EXECUTOR_MCP_SCRIPT],
        env: {
          HSM_EXECUTOR_URL: executorUrl,
          HSM_EXECUTOR_CONTROL_TOKEN: controlToken,
        },
      },
    },
  };
  // The owner pid in the name lets a later harness remove the file if this
  // process dies before its `finally` unlinks it: the file holds a token.
  const path = join(tmpdir(), `hsm-mcp-${process.pid}-${randomUUID()}.json`);
  await writeFile(path, JSON.stringify(config), { encoding: 'utf8', mode: 0o600 });
  return path;
}

const OWNED_MCP_CONFIG = /^hsm-mcp-(\d+)-[0-9a-f-]{36}\.json$/;
/** Pre-pid file names; only a crash can leave one behind. */
const LEGACY_MCP_CONFIG = /^hsm-mcp-[0-9a-f-]{36}\.json$/;
const LEGACY_MCP_CONFIG_MAX_AGE_MS = 24 * 60 * 60 * 1000;

export function processIsAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    // EPERM: the process exists but belongs to someone else.
    return (error as NodeJS.ErrnoException).code === 'EPERM';
  }
}

/**
 * Remove MCP config files whose owning harness process is gone. Returns the
 * removed file names.
 */
export async function sweepOrphanedMcpConfigs(
  dir: string = tmpdir(),
  isAlive: (pid: number) => boolean = processIsAlive,
  nowMs: number = Date.now(),
): Promise<string[]> {
  const removed: string[] = [];
  for (const name of await readdir(dir)) {
    const owned = OWNED_MCP_CONFIG.exec(name);
    if (owned) {
      const pid = Number(owned[1]);
      if (pid === process.pid || isAlive(pid)) continue;
    } else if (LEGACY_MCP_CONFIG.test(name)) {
      const info = await lstat(join(dir, name)).catch(() => null);
      if (!info?.isFile() || nowMs - info.mtimeMs < LEGACY_MCP_CONFIG_MAX_AGE_MS) continue;
    } else {
      continue;
    }
    // Another harness may sweep concurrently; a missing file is fine.
    await unlink(join(dir, name)).then(
      () => removed.push(name),
      () => undefined,
    );
  }
  return removed;
}

function now(): number {
  return Date.now();
}

function makeEvent(
  partial: Omit<CompletionEvent, 'success' | 'message' | 'ts_ms'> &
    Partial<Pick<CompletionEvent, 'success' | 'message' | 'ts_ms'>>,
): CompletionEvent {
  return {
    success: true,
    message: '',
    ts_ms: now(),
    ...partial,
  } as CompletionEvent;
}

type PendingInteraction = {
  kind: 'approval' | 'elicitation';
  resume_token: string;
  tool_name?: string;
  call_id?: string;
  message?: string;
  interaction?: Record<string, unknown>;
  ts_ms: number;
};

export type SessionHistoryRecord = {
  task_id: string;
  company_id?: string;
  run_id?: string;
  host_model_binding?: HostModelBinding;
  prompt?: string;
  session_id?: string;
  updated_at: string;
  last_state: HarnessState;
  last_resume_token?: string;
  last_assistant_text?: string;
  company_os_session_projection?: CompanyOsSessionProjection;
  company_os_bridge?: {
    status: 'ok' | 'unavailable' | 'refused';
    reason?: string;
    ingested_turn_id?: string;
  };
  dialogue_ingest_turn_id?: string;
  pending: PendingInteraction[];
  raw_lines: string[];
  events: CompletionEvent[];
};

import { SESSION_DIR, assertNoLegacySession, saveSessionRecord } from './session_storage.js';

function sanitizeTaskKey(taskId: string): string {
  return taskId
    .replace(/[^a-zA-Z0-9._-]+/g, '_')
    .replace(/^_+|_+$/g, '')
    .slice(0, 160) || 'task';
}

function sessionPath(taskId: string): string {
  return join(SESSION_DIR, `${sanitizeTaskKey(taskId)}.json`);
}

async function loadSession(taskId: string): Promise<SessionHistoryRecord> {
  const path = sessionPath(taskId);
  try {
    const raw = await readFile(path, 'utf8');
    const parsed = JSON.parse(raw) as SessionHistoryRecord;
    if (!parsed || parsed.task_id !== taskId) throw new Error(`Session identity mismatch at ${path}; existing history was preserved.`);
    return parsed;
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== 'ENOENT') throw error;
  }
  assertNoLegacySession(`${sanitizeTaskKey(taskId)}.json`);
  return {
    task_id: taskId,
    updated_at: new Date().toISOString(),
    last_state: 'queued',
    pending: [],
    raw_lines: [],
    events: [],
  };
}

async function saveSession(session: SessionHistoryRecord): Promise<void> {
  session.updated_at = new Date().toISOString();
  await saveSessionRecord(`${sanitizeTaskKey(session.task_id)}.json`, session);
}

export async function getSessionHistory(taskId: string): Promise<SessionHistoryRecord> {
  return loadSession(taskId);
}

/**
 * Read the local provider history and attach the canonical Company OS session
 * projection when the run is bound to one.  This is read-only; a missing
 * Company bearer/base never downgrades a later fork/rewind mutation.
 */
export async function getSessionHistoryWithCompanyOs(
  taskId: string,
): Promise<SessionHistoryRecord> {
  const session = await loadSession(taskId);
  if (!session.company_id || !session.run_id) return session;
  const bridge = await fetchCompanyOsSessionProjection({
    task_id: session.task_id,
    company_id: session.company_id,
    run_id: session.run_id,
    session_id: session.session_id,
    host_model_binding: session.host_model_binding,
  });
  session.company_os_bridge = {
    status: bridge.status,
    ...(bridge.reason ? { reason: bridge.reason } : {}),
  };
  if (bridge.projection) session.company_os_session_projection = bridge.projection;
  else delete session.company_os_session_projection;
  return session;
}

export async function getPendingInteractions(taskId: string): Promise<PendingInteraction[]> {
  const session = await loadSession(taskId);
  return session.pending;
}

export async function clearPendingInteraction(taskId: string, resumeToken: string): Promise<void> {
  const session = await loadSession(taskId);
  session.pending = session.pending.filter((p) => p.resume_token !== resumeToken);
  if (session.last_resume_token === resumeToken) {
    session.last_state = 'resuming';
  }
  await saveSession(session);
}

function stateEvent(
  event_type: string,
  harness_state: HarnessState,
  interaction_kind?: HarnessInteractionKind,
  resume_token?: string,
  interaction?: Record<string, unknown>,
  message = '',
): CompletionEvent {
  return makeEvent({
    event_type,
    success: event_type !== 'failed',
    message,
    harness_state,
    interaction_kind,
    resume_token,
    interaction,
    checkpoint_ref: resume_token ? `${event_type}:${resume_token}` : undefined,
  });
}

/**
 * Translate a single claude stream-json NDJSON line into zero or more
 * CompletionEvents using the same shape as Rust's runtime_control.rs.
 *
 * `toolNames` is a mutable map from tool_use_id → tool_name, built up as
 * `assistant` messages arrive so `tool_complete` events carry the name too.
 */
function translateLine(
  msg: ClaudeStreamLine,
  toolNames: Map<string, string>,
  hostModelBinding?: HostModelBinding,
): CompletionEvent[] {
  switch (msg.type) {
    case 'system':
      // The init frame is the first provider-owned observation of what the
      // CLI actually selected.  Do not let a valid-looking stream continue
      // when Claude ignored/reinterpreted the immutable admission binding:
      // the run receipt would otherwise claim authority over a model that did
      // not execute.  The caller tears down the child and surfaces this as a
      // protocol failure below.
      if (hostModelBinding) {
        validateObservedHostModel(hostModelBinding, msg.model);
      }
      // Emit an explicit state transition + synthetic tool_start for compatibility.
      return [
        stateEvent('state_transition', 'running', undefined, undefined, undefined, 'queued -> running'),
        makeEvent({
          event_type: 'tool_start',
          tool_name: 'claude_harness',
          call_id: msg.session_id,
          message: `Claude Code session ${msg.session_id} — model: ${msg.model}, tools: ${msg.tools.join(', ')}`,
        }),
      ];

    case 'assistant': {
      const am = msg as AssistantMessage;
      const events: CompletionEvent[] = [];
      for (const block of am.message.content) {
        if (block.type === 'tool_use') {
          // Track so tool_complete can carry the name
          toolNames.set(block.id, block.name);
          events.push(
            stateEvent(
              'waiting_tool',
              'waiting_tool',
              'tool_call',
              block.id,
              block.input,
              `${block.name} waiting_tool`,
            ),
          );
          if (block.name === 'resume') {
            events.push(
              stateEvent('resuming', 'resuming', 'operator_input', block.id, block.input, 'resume requested'),
            );
          }
          events.push(
            makeEvent({
              event_type: 'tool_start',
              tool_name: block.name,
              call_id: block.id,
              message: `${block.name} — starting`,
              input: block.input,
            }),
          );
        }
      }
      return events;
    }

    case 'user': {
      const um = msg as UserMessage;
      const events: CompletionEvent[] = [];
      if (Array.isArray(um.message.content)) {
        for (const block of um.message.content) {
          if (block.type !== 'tool_result') continue;
          const raw =
            typeof block.content === 'string'
              ? block.content
              : block.content.map((c) => c.text).join('');
          const isError = block.is_error === true;
          const resolvedName = toolNames.get(block.tool_use_id);
          events.push(
            makeEvent({
              event_type: isError ? 'tool_error' : 'tool_complete',
              tool_name: resolvedName,
              call_id: block.tool_use_id,
              success: !isError,
              message: raw.slice(0, 500),
              output_len: raw.length,
            }),
          );
          if (!isError) {
            const resumed = toolNames.get(block.tool_use_id) === 'resume';
            if (resumed) {
              events.push(stateEvent('state_transition', 'running', undefined, block.tool_use_id, undefined, 'resumed -> running'));
            }
          }
        }
      }
      return events;
    }

    case 'stream_event':
      return [
        makeEvent({
          event_type: 'stream_event',
          stream_event: msg.event,
        }),
      ];

    case 'result':
      if (msg.subtype === 'success') {
        return [
          stateEvent('state_transition', 'completed', undefined, undefined, undefined, 'running -> completed'),
          makeEvent({
            event_type: 'background_completion',
            success: true,
            message: msg.result ?? 'completed',
            cost_usd: msg.total_cost_usd,
            usage: msg.usage
              ? {
                  prompt_tokens: msg.usage.prompt_tokens ?? msg.usage.input_tokens,
                  completion_tokens: msg.usage.completion_tokens ?? msg.usage.output_tokens,
                  total_tokens: msg.usage.total_tokens,
                }
              : undefined,
          }),
        ];
      } else {
        const errMsg =
          'errors' in msg && msg.errors.length > 0
            ? msg.errors.join('; ')
            : msg.subtype;
        return [
          stateEvent('failed', 'failed', undefined, undefined, undefined, errMsg),
          makeEvent({
            event_type: 'background_completion',
            success: false,
            message: errMsg,
            cost_usd: msg.total_cost_usd,
            usage: msg.usage
              ? {
                  prompt_tokens: msg.usage.prompt_tokens ?? msg.usage.input_tokens,
                  completion_tokens: msg.usage.completion_tokens ?? msg.usage.output_tokens,
                  total_tokens: msg.usage.total_tokens,
                }
              : undefined,
          }),
        ];
      }

    default:
      return [];
  }
}

/**
 * Validate the provider-owned model observation against the immutable host
 * binding.  This is intentionally exact for the Claude CLI lane: unlike an
 * OpenRouter wrapper, Claude's `system.init.model` is already the canonical
 * model identifier and there is no safe alias to infer.
 */
export function validateObservedHostModel(
  binding: HostModelBinding,
  observedModel: string,
): void {
  validateHostModelBinding(binding);
  if (typeof observedModel !== 'string') {
    throw new Error('Claude system.init model observation is missing');
  }
  const observed = observedModel.trim();
  if (!observed || observed.length > 256 || /\s/u.test(observed) || /[\0\r\n]/u.test(observed)) {
    throw new Error('Claude system.init model observation is invalid');
  }
  if (observed !== binding.effective_model) {
    throw new Error(
      `Claude system.init model contradicts host binding (observed=${JSON.stringify(observed)}, effective=${JSON.stringify(binding.effective_model)})`,
    );
  }
}

/**
 * Claude Code's built-in file-mutation tools. On the governed lane these must
 * NOT edit workspace files directly: a builtin `Edit`/`Write` writes bytes into
 * the cwd without ever crossing the Company OS governance boundary (the io9
 * hashline edit path reached via the executor `execute` tool), so it bypasses
 * leases, collision-safety, and receipts (bead
 * hsm-claude-harness-govern-builtin-edits-tfn).
 */
const BUILTIN_FILE_MUTATION_TOOLS = ['Edit', 'Write', 'MultiEdit', 'NotebookEdit'];

/**
 * Whether builtin file-mutation tools are allowed for the claude driver.
 *
 * Fail-closed by default: the claude CLI driver disallows builtin edits so
 * governed edits are forced through the executor tool. `HSM_HARNESS_ALLOW_BUILTIN_EDITS=1`
 * is the explicit opt-out for legacy/ungoverned use, mirroring the executor
 * sandbox's `HSM_EXECUTOR_UNSANDBOXED` opt-out.
 */
export function builtinEditsAllowed(env: NodeJS.ProcessEnv = process.env): boolean {
  return env['HSM_HARNESS_ALLOW_BUILTIN_EDITS'] === '1';
}

/**
 * Resolves the tool-related CLI args (`--allowedTools` / `--disallowedTools`)
 * for a run. Pure and exported so the governance policy is unit-testable
 * without spawning claude.
 *
 * In executor mode the allow-list is restricted to `execute`,
 * so builtin edits cannot appear. In native mode `allowed_tools` may be empty,
 * which claude treats as "all tools allowed" — INCLUDING builtin Edit/Write.
 * That is the escape hatch this closes: unless explicitly opted out, the
 * builtins are (a) stripped from any explicit allow-list and (b) passed via
 * `--disallowedTools`, so they are refused even when the allow-list is empty.
 */
export function resolveToolArgs(
  req: RunRequest,
  mcpConfigPath: string | undefined,
  env: NodeJS.ProcessEnv = process.env,
): string[] {
  const args: string[] = [];
  const governEdits = !builtinEditsAllowed(env);

  if (mcpConfigPath) {
    args.push('--mcp-config', mcpConfigPath);
    const requestedTools = req.allowed_tools?.length
      ? req.allowed_tools
      : [...EXECUTOR_MODE_ALLOWED_TOOLS];
    const toolList = requestedTools.filter((tool) => EXECUTOR_MODE_ALLOWED_TOOLS.has(tool));
    if (toolList.length === 0) {
      throw new Error('executor MCP mode requires execute; ambient Claude tools are disabled');
    }
    args.push('--allowedTools', toolList.join(','));
  } else if (req.allowed_tools && req.allowed_tools.length > 0) {
    const allowed = governEdits
      ? req.allowed_tools.filter((tool) => !BUILTIN_FILE_MUTATION_TOOLS.includes(tool))
      : req.allowed_tools;
    if (allowed.length > 0) {
      args.push('--allowedTools', allowed.join(','));
    }
  }

  // Even when the allow-list is empty (native "all tools" mode), an explicit
  // disallow keeps builtin edits from mutating the workspace off-ledger.
  if (governEdits) {
    args.push('--disallowedTools', BUILTIN_FILE_MUTATION_TOOLS.join(','));
  }
  return args;
}

/**
 * Build the claude CLI args array from a RunRequest.
 * mcpConfigPath is optional — supplied when executor mode is active.
 */
export function selectedHostModel(binding?: HostModelBinding): string | undefined {
  if (!binding) return undefined;
  validateHostModelBinding(binding);
  const model = binding.effective_model.trim();
  if (model.startsWith('-')) {
    throw new Error('host model binding contains an invalid model identifier');
  }
  return model;
}

export function validateHostModelBinding(binding: HostModelBinding): void {
  const token = (name: string, value: unknown): string => {
    if (typeof value !== 'string') {
      throw new Error(`host model binding ${name} is required`);
    }
    const trimmed = value.trim();
    if (!trimmed || trimmed.length > 256 || /\s/u.test(trimmed) || /[\0\r\n]/u.test(trimmed)) {
      throw new Error(`host model binding ${name} is invalid`);
    }
    return trimmed;
  };
  if (binding.schema !== 'hsm.company_os.host_model_binding.v1') {
    throw new Error('host model binding schema is unsupported');
  }
  token('provider', binding.provider);
  token('model', binding.model);
  token('effective_model', binding.effective_model);
  token('source', binding.source);
  token('fallback_policy', binding.fallback_policy);
  token('attestation authority', binding.attestation?.authority);
  token('attestation reference', binding.attestation?.reference);
  if (binding.requested_model != null) token('requested_model', binding.requested_model);
  if (binding.fallback_reason != null) {
    const reason = binding.fallback_reason.trim();
    if (!reason || reason.length > 512 || /[\u0000-\u001f\u007f-\u009f]/u.test(reason)) {
      throw new Error('host model binding fallback_reason is invalid');
    }
  }
  if (!['codex_host', 'claude_host', 'zeron_selected', 'company_adopted_fallback'].includes(binding.source)) {
    throw new Error('host model binding source is unsupported');
  }
  if (!['deny', 'company_adopted'].includes(binding.fallback_policy)) {
    throw new Error('host model binding fallback policy is unsupported');
  }
  if (binding.fallback_policy === 'deny' && binding.fallback_reason) {
    throw new Error('host-selected model binding cannot carry a fallback reason');
  }
  if (binding.source === 'codex_host' &&
      (binding.provider !== 'codex' || binding.attestation.authority !== 'codex')) {
    throw new Error('codex host model binding authority contradicts provider');
  }
  if (binding.source === 'claude_host' &&
      (binding.provider !== 'claude' || binding.attestation.authority !== 'claude')) {
    throw new Error('claude host model binding authority contradicts provider');
  }
  if (binding.source === 'zeron_selected' && binding.attestation.authority !== 'zeron') {
    throw new Error('zeron model binding authority contradicts source');
  }
  if (binding.source === 'zeron_selected' &&
      !new Set([
        'anthropic',
        'google',
        'gemini',
        'ollama',
        'openai',
        'openrouter',
        'claude',
        'claude-code',
        'codex',
        'pi',
        'omp',
        'subs',
        'subscription',
        'local',
      ]).has(binding.provider.toLowerCase())) {
    throw new Error('zeron model binding provider is not an admitted Zeron lane');
  }
  const expectedAuthority = ({
    codex_host: 'codex',
    claude_host: 'claude',
    zeron_selected: 'zeron',
    company_adopted_fallback: 'company_os',
  } as Record<string, string>)[binding.source];
  if (!expectedAuthority || binding.attestation.authority !== expectedAuthority) {
    throw new Error('host model binding attestation authority contradicts source');
  }
  if (binding.source === 'company_adopted_fallback' &&
      (binding.fallback_policy !== 'company_adopted' || !binding.fallback_reason?.trim())) {
    throw new Error('company fallback model binding is incomplete');
  }
  if (binding.model !== binding.effective_model &&
      (binding.source !== 'company_adopted_fallback' || binding.requested_model !== binding.model)) {
    throw new Error('host model binding model/effective_model contradict without an explicit fallback request');
  }
  if (binding.requested_model != null && binding.requested_model !== binding.model) {
    throw new Error('host model binding requested_model contradicts model');
  }
  if (binding.source !== 'company_adopted_fallback' && binding.fallback_policy !== 'deny') {
    throw new Error('host-selected model binding must deny fallback');
  }
}

export function bindHostModel(
  events: CompletionEvent[],
  binding?: HostModelBinding,
): CompletionEvent[] {
  if (!binding) return events;
  return events.map((event) => ({
    ...event,
    host_model_binding: binding,
    provider: binding.provider,
    model: binding.effective_model,
    requested_model: binding.requested_model ?? undefined,
    effective_model: binding.effective_model,
    model_source: binding.source,
    fallback_reason: binding.fallback_reason,
  }));
}

export function buildArgs(req: RunRequest, mcpConfigPath?: string): string[] {
  const args: string[] = [
    '-p',
    req.prompt,
    '--output-format',
    'stream-json',
    '--verbose',
  ];

  if (req.max_turns != null && req.max_turns > 0) {
    args.push('--max-turns', String(req.max_turns));
  }

  const model = selectedHostModel(req.host_model_binding);
  if (model) args.push('--model', model);

  args.push(...resolveToolArgs(req, mcpConfigPath));
  return args;
}

/**
 * Environment for a Claude CLI child working for Company OS.
 *
 * Built from the child-env allowlist, so service credentials never reach the
 * CLI. Company context lives in Company OS, so the CLI's own auto memory is
 * off: it neither loads the operator's memory for this directory into a
 * company turn nor writes company facts into it. Both flags are applied after
 * `explicit`, so a request env cannot turn them back off.
 */
export function governedClaudeEnv(
  source: NodeJS.ProcessEnv,
  explicit: Record<string, string> = {},
): NodeJS.ProcessEnv {
  return claudeChildEnv(source, {
    ...explicit,
    CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: '1',
    CLAUDE_CODE_DISABLE_AUTO_MEMORY: '1',
  });
}

export function buildClaudeCliEnv(
  req: RunRequest,
  source: NodeJS.ProcessEnv = process.env,
): NodeJS.ProcessEnv {
  return governedClaudeEnv(source, {
    ...(req.env ?? {}),
    ...(req.resume_token ? { HSM_RESUME_TOKEN: req.resume_token } : {}),
    ...(req.checkpoint_ref ? { HSM_CHECKPOINT_REF: req.checkpoint_ref } : {}),
  });
}

export function resolveClaudeCommand(): { cmd: string; argsPrefix: string[] } {
  const requireLocal = (process.env['HSM_CLAUDE_CLI_REQUIRE_LOCAL'] ?? '').trim().toLowerCase();
  const localRequired =
    requireLocal === '1' ||
    requireLocal === 'true' ||
    requireLocal === 'yes' ||
    requireLocal === 'on';
  const configured = process.env['HSM_CLAUDE_CLI_PATH']?.trim()
  if (configured && configured.length > 0) {
    if (!existsSync(configured)) {
      throw new Error(`HSM_CLAUDE_CLI_PATH not found: ${configured}`);
    }
    if (configured.endsWith('.js')) {
      return { cmd: 'node', argsPrefix: [configured] }
    }
    return { cmd: configured, argsPrefix: [] }
  }
  if (localRequired) {
    throw new Error(
      'HSM_CLAUDE_CLI_REQUIRE_LOCAL=1 but HSM_CLAUDE_CLI_PATH is not set. ' +
        'Point it to external/claude-code-from-npm/package/cli.js',
    );
  }
  return { cmd: 'claude', argsPrefix: [] }
}

/** Detect elicitation JSON in a tool result string and return it or null. */
function detectElicitation(raw: string): {
  resumeToken: string;
  interaction: Record<string, unknown>;
} | null {
  // Fast path — only parse if the string looks like a waiting_for_interaction payload
  if (!raw.includes('waiting_for_interaction')) return null;
  try {
    const parsed = JSON.parse(raw.trim()) as {
      status?: string;
      executionId?: string;
      interaction?: unknown;
    };
    if (parsed.status === 'waiting_for_interaction' && parsed.executionId) {
      return {
        resumeToken: parsed.executionId,
        interaction: (parsed.interaction as Record<string, unknown> | undefined) ?? {},
      };
    }
  } catch {
    // Not JSON or not the right shape
  }
  return null;
}

/** Detect approval-like blockage from a tool result and return token/message. */
function detectApproval(raw: string): { resumeToken: string; message: string } | null {
  const low = raw.toLowerCase();
  const looksBlocked =
    low.includes('approval required') ||
    low.includes('paused_approval') ||
    low.includes('denied by approval');
  if (!looksBlocked) return null;
  const tokenMatch =
    /execution[_\s-]?id[:=\s]+([0-9a-f-]{36})/i.exec(raw) ??
    /approval[_\s-]?key[:=\s]+([a-zA-Z0-9._:-]+)/i.exec(raw);
  const token = tokenMatch?.[1]?.trim();
  if (!token) return null;
  return { resumeToken: token, message: raw.slice(0, 500) };
}

/**
 * Run a task via `claude -p --output-format stream-json` and yield
 * CompletionEvents as they arrive.
 *
 * When HSM_EXECUTOR_URL is set the harness injects an MCP config that
 * exposes the executor's execute tool to the Claude Code agent.
 */
export async function* runTask(req: RunRequest): AsyncGenerator<CompletionEvent> {
  // A standalone Claude process is an attended host lane.  Letting the CLI
  // resolve its own ambient/default model would make the run receipt
  // unverifiable, so the host binding is mandatory before any subprocess or
  // MCP config is created.
  if (!req.host_model_binding) {
    throw new Error('claude host model binding is required before starting a run');
  }
  validateHostModelBinding(req.host_model_binding);
  // `claude -p` is a Claude-host execution surface. A Codex, Zeron, or
  // non-Claude Company fallback binding must never be translated into a
  // Claude CLI model flag; that would silently change the model authority.
  if (
    req.host_model_binding.provider !== 'claude' ||
    req.host_model_binding.source !== 'claude_host'
  ) {
    throw new Error(
      `claude CLI execution requires an attended Claude host binding; received ${req.host_model_binding.source}/${req.host_model_binding.provider}`,
    );
  }
  const executorUrl = process.env['HSM_EXECUTOR_URL']?.trim() || null;
  const session = await loadSession(req.task_id);
  const bindingJson = JSON.stringify(req.host_model_binding);
  if (
    session.host_model_binding &&
    JSON.stringify(session.host_model_binding) !== bindingJson
  ) {
    throw new Error('Claude session host model binding contradicts the new run binding');
  }
  if (session.company_id && req.company_id && session.company_id !== req.company_id) {
    throw new Error('Claude session company identity contradicts the new run');
  }
  if (session.run_id && req.run_id && session.run_id !== req.run_id) {
    throw new Error('Claude session run identity contradicts the new run');
  }
  if (req.company_id) session.company_id = req.company_id;
  if (req.run_id) session.run_id = req.run_id;
  session.host_model_binding = req.host_model_binding;
  session.prompt = req.prompt;
  await saveSession(session);

  // Write MCP config for executor mode; undefined means native Claude Code tools
  let mcpConfigPath: string | undefined;
  if (executorUrl) {
    mcpConfigPath = await writeMcpConfig(executorUrl, req.task_id);
  }

  try {
  const args = buildArgs(req, mcpConfigPath);
  const claudeExec = resolveClaudeCommand();
  const spawnArgs = [...claudeExec.argsPrefix, ...args];
  const cwd = req.cwd ?? process.cwd();

  const env = buildClaudeCliEnv(req);

  const child = spawn(claudeExec.cmd, spawnArgs, {
    cwd,
    env,
    stdio: ['ignore', 'pipe', 'pipe'],
  });

  // Relay stderr to our own stderr for debugging
  child.stderr?.on('data', (chunk: Buffer) => {
    process.stderr.write(chunk);
  });

  // tool_use_id → tool_name — populated from `assistant` messages so that
  // `tool_complete` events carry the name the Rust evidence gates need.
  const toolNames = new Map<string, string>();

  const rl = readline.createInterface({
    input: child.stdout,
    crlfDelay: Infinity,
    terminal: false,
  });

  // We need to co-ordinate between readline events and the generator consumer.
  // We use a simple callback-driven queue with a promise gate.
  const eventQueue: CompletionEvent[] = [];
  let notifyConsumer: (() => void) | null = null;
  let procDone = false;
  let procError: Error | null = null;
  let protocolFailureEmitted = false;

  function enqueue(events: CompletionEvent[]): void {
    if (events.length === 0) return;
    eventQueue.push(...events);
    notifyConsumer?.();
    notifyConsumer = null;
  }

  if (req.resume_token) {
    const resumeEvents = bindHostModel([
      stateEvent(
        'resuming',
        'resuming',
        'operator_input',
        req.resume_token,
        req.checkpoint_ref ? { checkpoint_ref: req.checkpoint_ref } : undefined,
        'resume requested by caller',
      ),
    ], req.host_model_binding);
    await recordEvents(resumeEvents);
    enqueue(resumeEvents);
  }

  async function recordRawLine(line: string): Promise<void> {
    // Keep most-recent rolling history (avoid unbounded growth).
    session.raw_lines.push(line);
    if (session.raw_lines.length > 3000) session.raw_lines.splice(0, session.raw_lines.length - 3000);
    await saveSession(session);
  }

  async function recordEvents(events: CompletionEvent[]): Promise<void> {
    if (events.length === 0) return;
    session.events.push(...events);
    if (session.events.length > 3000) session.events.splice(0, session.events.length - 3000);
    for (const ev of events) {
      if (ev.call_id && !session.session_id && ev.event_type === 'tool_start' && ev.tool_name === 'claude_harness') {
        session.session_id = ev.call_id;
      }
      if (ev.harness_state) session.last_state = ev.harness_state;
      if (ev.resume_token) session.last_resume_token = ev.resume_token;
      if (ev.event_type === 'background_completion') {
        session.last_assistant_text = ev.message.slice(0, 64_000);
      }
    }
    await saveSession(session);

    // Only a successful provider result is a dialogue turn.  The Company OS
    // projection is fetched first so the bridge uses the server-owned session
    // identity (never a guessed Claude token), then the idempotent ingest call
    // records the completed turn.  Missing auth/base is reported in the local
    // history and never becomes an unauthenticated mutation.
    const completed = events.find(
      (ev) => ev.event_type === 'background_completion' && ev.success && ev.message,
    );
    if (
      completed &&
      !session.dialogue_ingest_turn_id &&
      session.company_id &&
      session.run_id &&
      session.prompt
    ) {
      const projection = await fetchCompanyOsSessionProjection({
        task_id: session.task_id,
        company_id: session.company_id,
        run_id: session.run_id,
        session_id: session.session_id,
        host_model_binding: session.host_model_binding,
      });
      if (projection.projection) {
        session.company_os_session_projection = projection.projection;
      } else delete session.company_os_session_projection;
      const bridge = await ingestCompanyOsDialogueTurn(
        {
          task_id: session.task_id,
          company_id: session.company_id,
          run_id: session.run_id,
          session_id: session.session_id,
          host_model_binding: session.host_model_binding,
        },
        session.prompt,
        completed.message,
        projection.projection,
      );
      session.company_os_bridge = {
        status: bridge.status,
        ...(bridge.reason ? { reason: bridge.reason } : {}),
      };
      if (bridge.status === 'ok') {
        // The turn id is deterministic in the bridge, so a response-loss retry
        // remains safe while this local marker prevents duplicate calls in one
        // process.  Keep the digest-like opaque marker out of provider output.
        session.dialogue_ingest_turn_id = dialogueTurnId(
          {
            task_id: session.task_id,
            company_id: session.company_id,
            run_id: session.run_id,
            session_id: session.session_id,
            host_model_binding: session.host_model_binding,
          },
          session.prompt,
          completed.message,
        );
        session.company_os_bridge.ingested_turn_id = session.dialogue_ingest_turn_id;
      }
      await saveSession(session);
    }
  }

  rl.on('line', async (line: string) => {
    const trimmed = line.trim();
    if (!trimmed) return;
    await recordRawLine(trimmed);
    try {
      const msg = JSON.parse(trimmed) as ClaudeStreamLine;
      const events = translateLine(msg, toolNames, req.host_model_binding);

      // Check every tool_complete event's message for executor elicitation payload
      const augmented: CompletionEvent[] = [];
      for (const ev of events) {
        augmented.push(ev);
        if (ev.event_type === 'tool_complete') {
          const elicit = detectElicitation(ev.message);
          if (elicit) {
            const waiting = stateEvent(
              'waiting_elicitation',
              'waiting_elicitation',
              'elicitation',
              elicit.resumeToken,
              elicit.interaction,
              'waiting_for_interaction',
            );
            const checkpoint = stateEvent(
              'checkpoint_write',
              'checkpointed',
              'elicitation',
              elicit.resumeToken,
              elicit.interaction,
              'elicitation checkpoint persisted',
            );
            session.pending.push({
              kind: 'elicitation',
              resume_token: elicit.resumeToken,
              tool_name: ev.tool_name ?? undefined,
              call_id: ev.call_id ?? undefined,
              message: waiting.message,
              interaction: elicit.interaction,
              ts_ms: Date.now(),
            });
            augmented.push(waiting, checkpoint);
          }
          const approval = detectApproval(ev.message);
          if (approval) {
            const waiting = stateEvent(
              'waiting_approval',
              'waiting_approval',
              'approval',
              approval.resumeToken,
              { message: approval.message, tool_name: ev.tool_name, call_id: ev.call_id },
              approval.message,
            );
            const checkpoint = stateEvent(
              'checkpoint_write',
              'checkpointed',
              'approval',
              approval.resumeToken,
              { message: approval.message, tool_name: ev.tool_name, call_id: ev.call_id },
              'approval checkpoint persisted',
            );
            session.pending.push({
              kind: 'approval',
              resume_token: approval.resumeToken,
              tool_name: ev.tool_name ?? undefined,
              call_id: ev.call_id ?? undefined,
              message: approval.message,
              interaction: { message: approval.message },
              ts_ms: Date.now(),
            });
            augmented.push(waiting, checkpoint);
          }
        }
      }
      const boundEvents = bindHostModel(augmented, req.host_model_binding);
      await recordEvents(boundEvents);
      enqueue(boundEvents);
    } catch (error) {
      // Non-JSON lines are expected on the CLI's stdout guard, but a typed
      // model-authority refusal must never be swallowed as stray output.
      if (error instanceof SyntaxError) return;
      if (!procError) {
        procError = error instanceof Error ? error : new Error(String(error));
      }
      if (!protocolFailureEmitted) {
        protocolFailureEmitted = true;
        const failed = bindHostModel(
          [stateEvent('failed', 'failed', undefined, undefined, undefined, procError.message)],
          req.host_model_binding,
        );
        void recordEvents(failed);
        enqueue(failed);
      }
      child.kill('SIGTERM');
    }
  });

  child.on('close', (code: number | null) => {
    procDone = true;
    if (code !== null && code !== 0) {
      if (!procError) procError = new Error(`claude exited with code ${code}`);
      if (!protocolFailureEmitted) {
        void recordEvents(bindHostModel(
          [stateEvent('failed', 'failed', undefined, undefined, undefined, procError.message)],
          req.host_model_binding,
        ));
      }
    } else {
      if (!procError) {
        void recordEvents(bindHostModel(
          [stateEvent('state_transition', 'completed', undefined, undefined, undefined, 'process closed')],
          req.host_model_binding,
        ));
      }
    }
    notifyConsumer?.();
    notifyConsumer = null;
  });

  // Drain the queue, yielding events as they arrive.
    while (true) {
      while (eventQueue.length > 0) {
        yield eventQueue.shift()!;
      }
      if (procDone) {
        // Flush any last events that may have landed before the close callback fired.
        while (eventQueue.length > 0) {
          yield eventQueue.shift()!;
        }
        if (procError) throw procError;
        break;
      }
      // Park until enqueue() or close() fires notifyConsumer.
      await new Promise<void>((resolve) => {
        notifyConsumer = resolve;
      });
    }
  } finally {
    // Clean up temp MCP config file
    if (mcpConfigPath) {
      await unlink(mcpConfigPath).catch(() => {});
    }
  }
}
