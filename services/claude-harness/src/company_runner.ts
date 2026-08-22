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
  const res = await fetch(`${base}/api/company/tasks/${encodeURIComponent(taskId)}`);
  if (res.ok) {
    const j = (await responseJsonLimited(res)) as { task?: { company_id?: string }; company_id?: string };
    const id = j.task?.company_id ?? j.company_id;
    if (typeof id === 'string' && id.trim()) return id.trim();
  }
  const list = await fetch(`${base}/api/company/companies`);
  if (list.ok) {
    const j = (await list.json()) as { companies?: Array<{ id?: string }> };
    const first = j.companies?.[0]?.id;
    if (typeof first === 'string' && first.trim()) return first.trim();
  }
  throw new Error(
    'company_id required: set HSM_COMPANY_ID or pass company_id on RunRequest',
  );
}

type TaskRunSnapshot = {
  run_id?: string;
  status?: string;
  tool_calls?: number;
  log_tail?: string;
};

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

async function fetchTaskRun(
  companyId: string,
  taskId: string,
): Promise<TaskRunSnapshot | null> {
  const res = await fetch(
    `${hsmBase()}/api/company/companies/${encodeURIComponent(companyId)}/tasks`,
  );
  if (!res.ok) return null;
  const j = (await responseJsonLimited(res)) as {
    tasks?: Array<{ id: string; run?: TaskRunSnapshot | null }>;
  };
  const row = (j.tasks ?? []).find((t) => t.id === taskId);
  return row?.run ?? null;
}

const TOOL_LINE =
  /\b(tool_start|tool_completion|tools\.call|company_[a-z0-9_]+|rlm step|execute\b|bash\b|list_directory|read_file)\b/i;

function emitLinesAsToolEvents(
  chunk: string,
  seen: Set<string>,
  hostModelBinding?: HostModelBinding,
): CompletionEvent[] {
  const out: CompletionEvent[] = [];
  for (const line of chunk.split('\n')) {
    const t = line.trim();
    if (!t || !TOOL_LINE.test(t)) continue;
    const key = t.slice(0, 200);
    if (seen.has(key)) continue;
    seen.add(key);
    const m = t.match(/company_[a-z0-9_]+|tools\.call\(['"]([^'"]+)/i);
    const toolName = m?.[0] ?? 'worker_tool';
    out.push(
      makeEvent({
        event_type: 'tool_start',
        tool_name: toolName.replace(/^tools\.call\(['"]/, '').slice(0, 64),
        harness_state: 'waiting_tool',
        message: t.slice(0, 4000),
        host_model_binding: hostModelBinding,
      }),
    );
    out.push(
      makeEvent({
        event_type: 'tool_completion',
        tool_name: toolName.replace(/^tools\.call\(['"]/, '').slice(0, 64),
        harness_state: 'running',
        success: true,
        message: t.slice(0, 4000),
        host_model_binding: hostModelBinding,
      }),
    );
  }
  return out;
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
  const pollMs = Math.max(500, parseInt(process.env['HSM_HARNESS_POLL_MS'] ?? '2000', 10) || 2000);

  yield makeEvent({
    event_type: 'state_transition',
    harness_state: 'queued',
    message: `company harness backend=${backend}`,
    task_key: taskId,
    host_model_binding: req.host_model_binding,
  });

  yield makeEvent({
    event_type: 'state_transition',
    harness_state: 'running',
    message: `dispatch execute-worker (${backend})`,
    task_key: taskId,
    host_model_binding: req.host_model_binding,
  });

  const workerLane =
    req.worker_lane?.trim() ||
    process.env['HSM_DEFAULT_WORKER_LANE']?.trim() ||
    'worker_full';

  const execBody = buildExecuteWorkerBody(req, backend, workerLane);

  const execRes = await fetch(
    `${hsmBase()}/api/company/tasks/${encodeURIComponent(taskId)}/execute-worker`,
    {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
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
  if (admittedRunId) req.run_id = admittedRunId;

  const deadline = Date.now() + maxWaitMs;
  let lastTail = '';
  let lastToolCalls = 0;
  const seenLines = new Set<string>();
  let lastSnap: TaskRunSnapshot | null = null;

  while (Date.now() < deadline) {
    const snap = await fetchTaskRun(companyId, taskId);
    if (snap) {
      lastSnap = snap;
      if (snap.run_id?.trim()) req.run_id = snap.run_id.trim();
      const tail = snap.log_tail ?? '';
      const toolCalls = snap.tool_calls ?? 0;
      if (toolCalls > lastToolCalls) {
        const deltaCalls = toolCalls - lastToolCalls;
        lastToolCalls = toolCalls;
        for (let i = 0; i < deltaCalls; i++) {
          yield makeEvent({
            event_type: 'tool_start',
            tool_name: 'worker_tool',
            harness_state: 'waiting_tool',
            message: `execute-worker tool_calls=${toolCalls}`,
            task_key: taskId,
            host_model_binding: req.host_model_binding,
          });
          yield makeEvent({
            event_type: 'tool_completion',
            tool_name: 'worker_tool',
            harness_state: 'running',
            success: true,
            message: `execute-worker tool_calls=${toolCalls}`,
            task_key: taskId,
            host_model_binding: req.host_model_binding,
          });
        }
      }
      if (tail.length > lastTail.length) {
        const delta = tail.slice(lastTail.length);
        lastTail = tail;
        for (const ev of emitLinesAsToolEvents(delta, seenLines, req.host_model_binding)) {
          yield ev;
        }
      }
      const st = (snap.status ?? '').toLowerCase();
      if (st === 'success' || st === 'error') {
        const ok = st === 'success';
        const toolCalls = snap.tool_calls ?? 0;
        yield makeEvent({
          event_type: 'background_completion',
          success: ok,
          harness_state: ok ? 'completed' : 'failed',
          message: tail.slice(-4000) || `worker ${st}`,
          task_key: taskId,
          output_len: toolCalls,
          host_model_binding: req.host_model_binding,
        });
        return;
      }
    }
    await new Promise((r) => setTimeout(r, pollMs));
  }

  yield makeEvent({
    event_type: 'background_completion',
    success: false,
    harness_state: 'failed',
    message:
      lastSnap?.log_tail?.slice(-2000) ||
      `timed out after ${maxWaitMs}ms waiting for execute-worker`,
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
