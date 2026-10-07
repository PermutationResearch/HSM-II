/**
 * Model-agnostic Company OS harness — Codex/Claude-Code *shape*, any LLM backend.
 *
 * Drives `POST …/execute-worker` on hsm_console (`rlm_repl` or `hsm_native_worker`) and maps
 * progress to CompletionEvent NDJSON. The model comes from the immutable host
 * binding; an unattended caller must explicitly provide the Company-adopted
 * fallback binding rather than relying on this process's environment.
 *
 * Set `HSM_HARNESS_DRIVER=company` (default for local stack). Use `claude` only when you want
 * the Claude Code CLI subprocess path in `runner.ts`.
 */
import type { CompletionEvent, HostModelBinding, RunRequest } from './types.js';
import { validateHostModelBinding } from './runner.js';

function now(): number {
  return Date.now();
}

function makeEvent(
  partial: Omit<CompletionEvent, 'success' | 'message' | 'ts_ms'> &
    Partial<Pick<CompletionEvent, 'success' | 'message' | 'ts_ms'>>,
): CompletionEvent {
  const event = {
    success: true,
    message: '',
    ts_ms: now(),
    ...partial,
  } as CompletionEvent;
  const binding = event.host_model_binding;
  if (binding) {
    event.provider = binding.provider;
    // `model` is the effective identity on the provider-neutral event.  A
    // Company-adopted fallback may retain the originally requested model in
    // `binding.model` while routing to `binding.effective_model`; publishing
    // the requested value here would make lightweight consumers disagree with
    // the receipt and v2 event projection.
    event.model = binding.effective_model;
    event.requested_model = binding.requested_model ?? undefined;
    event.effective_model = binding.effective_model;
    event.model_source = binding.source;
    event.fallback_reason = binding.fallback_reason;
  }
  return event;
}

async function responseTextLimited(res: Response, maxBytes = 65_536): Promise<string> {
  if (!res.body) return '';
  const reader = res.body.getReader();
  const decoder = new TextDecoder();
  let text = '';
  let bytes = 0;
  while (bytes < maxBytes) {
    const { done, value } = await reader.read();
    if (done) break;
    const take = value.subarray(0, Math.max(0, maxBytes - bytes));
    bytes += take.byteLength;
    text += decoder.decode(take, { stream: bytes < maxBytes });
    if (take.byteLength < value.byteLength) {
      text += '\n[truncated]';
      await reader.cancel().catch(() => {});
      break;
    }
  }
  return text + decoder.decode();
}

async function responseJsonLimited(res: Response, maxBytes = 1_048_576): Promise<unknown> {
  const text = await responseTextLimited(res, maxBytes);
  return text.trim() ? JSON.parse(text) : {};
}

function hsmBase(): string {
  return (
    process.env['HSM_CONSOLE_URL']?.trim() ||
    process.env['HSM_URL']?.trim() ||
    'http://127.0.0.1:3847'
  ).replace(/\/$/, '');
}

function companyHeaders(): Record<string, string> {
  const headers: Record<string, string> = { 'Content-Type': 'application/json' };
  const bearer =
    process.env['HSM_COMPANY_API_BEARER_TOKEN']?.trim() ||
    process.env['HSM_COMPANY_API_TOKEN']?.trim();
  if (!bearer) {
    throw new Error(
      'company harness requires HSM_COMPANY_API_BEARER_TOKEN or HSM_COMPANY_API_TOKEN',
    );
  }
  const principal = process.env['HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN']?.trim();
  headers.Authorization = `Bearer ${bearer}`;
  if (principal) headers['x-hsm-principal-token'] = principal;
  return headers;
}

function workerBackend(req?: RunRequest): 'rlm_repl' | 'hsm_native_worker' {
  const b = (
    req?.worker_backend?.trim() ||
    process.env['HSM_HARNESS_WORKER_BACKEND'] ||
    process.env['HSM_EXECUTE_WORKER_BACKEND'] ||
    process.env['HSM_CONSOLE_CODE_AGENT'] ||
    'rlm_repl'
  )
    .trim()
    .toLowerCase();
  if (b === 'native_hermes' || b === 'hsm_native_worker' || b === 'react' || b === 'hermes' || b === 'native') {
    return 'hsm_native_worker';
  }
  return 'rlm_repl';
}

async function resolveCompanyId(taskId: string, hint?: string): Promise<string> {
  if (hint?.trim()) return hint.trim();
  const fromEnv = process.env['HSM_COMPANY_ID']?.trim();
  if (fromEnv) return fromEnv;
  const base = hsmBase();
  const res = await fetch(`${base}/api/company/tasks/${encodeURIComponent(taskId)}`, {
    headers: companyHeaders(),
  });
  if (res.ok) {
    const j = (await responseJsonLimited(res)) as { task?: { company_id?: string }; company_id?: string };
    const id = j.task?.company_id ?? j.company_id;
    if (typeof id === 'string' && id.trim()) return id.trim();
  }
  const list = await fetch(`${base}/api/company/companies`, { headers: companyHeaders() });
  if (list.ok) {
    const j = (await list.json()) as { companies?: Array<{ id?: string }> };
    const first = j.companies?.[0]?.id;
    if (typeof first === 'string' && first.trim()) return first.trim();
  }
  throw new Error(
    'company_id required: set HSM_COMPANY_ID or pass company_id on RunRequest',
  );
}

function responseRunId(value: unknown): string | undefined {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return undefined;
  const object = value as Record<string, unknown>;
  const direct = object['run_id'];
  if (typeof direct === 'string' && direct.trim()) return direct.trim();
  const run = object['run'];
  if (run && typeof run === 'object' && !Array.isArray(run)) {
    const nested = (run as Record<string, unknown>)['run_id'];
    if (typeof nested === 'string' && nested.trim()) return nested.trim();
  }
  return undefined;
}

export type CompanyTaskEventRow = {
  id?: string;
  seq: number;
  event_type: string;
  payload?: unknown;
  created_at?: string;
};

function eventPayload(row: CompanyTaskEventRow): Record<string, unknown> {
  return row.payload && typeof row.payload === 'object' && !Array.isArray(row.payload)
    ? (row.payload as Record<string, unknown>)
    : {};
}

export function companyTaskEventRunId(row: CompanyTaskEventRow): string | undefined {
  const runId = eventPayload(row)['run_id'];
  return typeof runId === 'string' && runId.trim() ? runId.trim() : undefined;
}

const TERMINAL_EVENT_TYPES = new Set([
  'execution_complete',
  'execution_settlement_pending',
  'execution_error',
  'run_failed',
  'run_error',
  'execution_dead_letter',
]);

export function isCompanyTaskTerminalEvent(row: CompanyTaskEventRow): boolean {
  return TERMINAL_EVENT_TYPES.has(row.event_type);
}

export function toCompanyCompletionEvent(
  row: CompanyTaskEventRow,
  taskId: string,
  companyId: string,
  runId: string,
  hostModelBinding?: HostModelBinding,
): CompletionEvent {
  const payload = eventPayload(row);
  const status = typeof payload['status'] === 'string' ? payload['status'].toLowerCase() : '';
  const failed =
    ['execution_error', 'run_failed', 'run_error', 'execution_dead_letter'].includes(row.event_type) ||
    ['error', 'failed', 'failure'].includes(status);
  const cancelled = ['cancelled', 'canceled'].includes(status);
  const settlementPending = row.event_type === 'execution_settlement_pending';
  const summary =
    (typeof payload['summary'] === 'string' && payload['summary']) ||
    (typeof payload['reason'] === 'string' && payload['reason']) ||
    row.event_type;
  const createdAt = row.created_at ? Date.parse(row.created_at) : NaN;
  return {
    event_type: row.event_type,
    run_id: runId,
    task_id: taskId,
    company_id: companyId,
    sequence: row.seq,
    success: !failed && !cancelled,
    message: summary.slice(0, 4000),
    ts_ms: Number.isFinite(createdAt) ? createdAt : now(),
    stream_event: row,
    ...(typeof payload['tool_name'] === 'string' ? { tool_name: payload['tool_name'] } : {}),
    harness_state: failed
      ? 'failed'
      : cancelled
        ? 'cancelled'
        : settlementPending
          ? 'paused'
          : isCompanyTaskTerminalEvent(row)
            ? 'completed'
            : 'running',
    ...(hostModelBinding ? { host_model_binding: hostModelBinding } : {}),
  };
}

export async function* runCompanyTask(req: RunRequest): AsyncGenerator<CompletionEvent> {
  if (!req.host_model_binding) {
    yield makeEvent({
      event_type: 'background_completion',
      success: false,
      harness_state: 'failed',
      message: 'company harness requires an authenticated host_model_binding',
    });
    return;
  }
  try {
    validateHostModelBinding(req.host_model_binding);
  } catch (error) {
    yield makeEvent({
      event_type: 'background_completion',
      success: false,
      harness_state: 'failed',
      message: String(error),
      host_model_binding: req.host_model_binding,
    });
    return;
  }
  const taskId = req.task_id?.trim();
  if (!taskId) {
    yield makeEvent({
      event_type: 'background_completion',
      success: false,
      harness_state: 'failed',
      message: 'task_id required',
      host_model_binding: req.host_model_binding,
    });
    return;
  }

  const companyId = await resolveCompanyId(taskId, req.company_id);
  const backend = workerBackend(req);
  const maxWaitMs = Math.max(
    30_000,
    parseInt(process.env['HSM_HARNESS_MAX_WAIT_MS'] ?? '600000', 10) || 600_000,
  );
  const pollMs = Math.max(100, parseInt(process.env['HSM_HARNESS_POLL_MS'] ?? '1000', 10) || 1000);

  const workerLane =
    req.worker_lane?.trim() ||
    process.env['HSM_DEFAULT_WORKER_LANE']?.trim() ||
    'worker_full';

  const execBody = buildExecuteWorkerBody(req, backend, workerLane);

  const execRes = await fetch(
    `${hsmBase()}/api/company/tasks/${encodeURIComponent(taskId)}/execute-worker`,
    {
      method: 'POST',
      headers: companyHeaders(),
      body: JSON.stringify(execBody),
    },
  );

  if (!execRes.ok) {
    const errText = await responseTextLimited(execRes).catch(() => execRes.statusText);
    yield makeEvent({
      event_type: 'background_completion',
      success: false,
      harness_state: 'failed',
      message: `execute-worker failed: ${errText || execRes.statusText}`,
      task_key: taskId,
      host_model_binding: req.host_model_binding,
    });
    return;
  }

  // The admission response owns the canonical run identity.  Carry it onto
  // the mutable request object so the server can enrich compatibility events
  // and the v2 bridge can use it without guessing from a task key.
  const admitted = await responseJsonLimited(execRes).catch(() => null);
  const admittedRunId = responseRunId(admitted);
  if (!admittedRunId) {
    yield makeEvent({
      event_type: 'background_completion',
      success: false,
      harness_state: 'failed',
      message: 'execute-worker response did not include the admitted run_id',
      task_key: taskId,
      host_model_binding: req.host_model_binding,
    });
    return;
  }
  req.run_id = admittedRunId;

  const deadline = Date.now() + maxWaitMs;
  let afterSeq = 0;

  while (Date.now() < deadline) {
    const url = new URL(
      `${hsmBase()}/api/company/tasks/${encodeURIComponent(taskId)}/events`,
    );
    url.searchParams.set('after_seq', String(afterSeq));
    url.searchParams.set('limit', '500');
    const eventsRes = await fetch(url, {
      headers: companyHeaders(),
      signal: AbortSignal.timeout(Math.max(1_000, pollMs * 2)),
    });
    if (!eventsRes.ok) {
      const errText = await responseTextLimited(eventsRes).catch(() => eventsRes.statusText);
      throw new Error(`task events request failed: ${errText || eventsRes.statusText}`);
    }
    const page = (await responseJsonLimited(eventsRes)) as { events?: CompanyTaskEventRow[] };
    const rows = Array.isArray(page.events) ? page.events : [];
    let sawTerminal = false;
    for (const row of rows) {
      if (!Number.isSafeInteger(row.seq) || row.seq <= afterSeq) continue;
      afterSeq = row.seq;
      if (companyTaskEventRunId(row) !== admittedRunId) continue;
      const event = toCompanyCompletionEvent(
        row,
        taskId,
        companyId,
        admittedRunId,
        req.host_model_binding,
      );
      // This is already a durable Company OS event. The outer server must not
      // mirror it back as a second receipt.
      event.source = 'company_os';
      yield event;
      if (isCompanyTaskTerminalEvent(row)) {
        sawTerminal = true;
        break;
      }
    }
    if (sawTerminal) return;
    await new Promise((r) => setTimeout(r, pollMs));
  }

  yield makeEvent({
    event_type: 'background_completion',
    success: false,
    harness_state: 'failed',
    message: `timed out after ${maxWaitMs}ms waiting for a terminal Company OS task event`,
    task_key: taskId,
    host_model_binding: req.host_model_binding,
  });
}

export function buildExecuteWorkerBody(
  req: RunRequest,
  backend: 'rlm_repl' | 'hsm_native_worker',
  workerLane: string,
): Record<string, unknown> {
  return {
    actor: process.env['HSM_HARNESS_ACTOR']?.trim() || 'company-harness',
    skill_slug: req.skill_slug?.trim() || 'repo-intel',
    prompt: req.prompt,
    backend,
    worker_lane: workerLane,
    ...(req.host_model_binding ? { host_model_binding: req.host_model_binding } : {}),
  };
}
