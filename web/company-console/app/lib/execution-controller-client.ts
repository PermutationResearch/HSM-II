import { asArray, asObject } from "@/app/lib/runtime-contract";

type ApiErrorShape = { error?: string };

async function readJson(res: Response): Promise<unknown> {
  return res.json().catch(() => ({}));
}

function errorFromJson(json: unknown, fallback: string): string {
  const o = asObject(json);
  const e = o?.error;
  return typeof e === "string" && e.trim() ? e : fallback;
}

export type ExecutionEventRow = {
  seq: number;
  event_type: string;
  actor: string;
  payload: Record<string, unknown>;
  created_at?: string;
};

export async function fetchTaskExecutionEvents(
  apiBase: string,
  taskId: string,
  afterSeq = 0,
): Promise<{ events: ExecutionEventRow[]; last_seq: number | null }> {
  const q = afterSeq > 0 ? `?after_seq=${afterSeq}` : "";
  const res = await fetch(`${apiBase}/api/company/tasks/${taskId}/events${q}`);
  const json = await readJson(res);
  if (!res.ok) throw new Error(errorFromJson(json, res.statusText));
  const o = asObject(json);
  const events = asArray(o?.events).map((row) => {
    const r = asObject(row) ?? {};
    return {
      seq: typeof r.seq === "number" ? r.seq : 0,
      event_type: typeof r.event_type === "string" ? r.event_type : "unknown",
      actor: typeof r.actor === "string" ? r.actor : "system",
      payload: (asObject(r.payload) ?? {}) as Record<string, unknown>,
      created_at: typeof r.created_at === "string" ? r.created_at : undefined,
    };
  });
  const last = o?.last_seq;
  return {
    events,
    last_seq: typeof last === "number" ? last : events.at(-1)?.seq ?? null,
  };
}

export async function forkTaskExecution(
  apiBase: string,
  taskId: string,
  fromSeq: number,
): Promise<{ dest_task_id: string; src_task_id: string }> {
  const res = await fetch(`${apiBase}/api/company/tasks/${taskId}/fork`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ from_seq: fromSeq }),
  });
  const json = await readJson(res);
  if (!res.ok) throw new Error(errorFromJson(json, res.statusText));
  const o = asObject(json) ?? {};
  return {
    dest_task_id: String(o.dest_task_id ?? ""),
    src_task_id: String(o.src_task_id ?? taskId),
  };
}

export async function listExecutionBackends(
  apiBase: string,
): Promise<{ backends: { id: string; label: string; available: boolean }[] }> {
  const res = await fetch(`${apiBase}/api/company/execution/registry`);
  const json = await readJson(res);
  if (!res.ok) throw new Error(errorFromJson(json, res.statusText));
  const o = asObject(json);
  const backends = asArray(o?.backends).map((b) => {
    const row = asObject(b) ?? {};
    return {
      id: typeof row.id === "string" ? row.id : "unknown",
      label: typeof row.label === "string" ? row.label : "unknown",
      available: row.available === true,
    };
  });
  return { backends };
}

export async function dispatchTaskToGpuExecutor(
  apiBase: string,
  companyId: string,
  taskId: string,
): Promise<Record<string, unknown>> {
  const res = await fetch(
    `${apiBase}/api/company/companies/${encodeURIComponent(companyId)}/tasks/${encodeURIComponent(taskId)}/dispatch`,
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ auto_select_executor: true, checkout: true }),
    },
  );
  const json = await readJson(res);
  if (!res.ok) throw new Error(errorFromJson(json, res.statusText));
  return (asObject(json) ?? {}) as Record<string, unknown>;
}

/** Uses execution controller; `remote_daemon` auto-dispatches to mesh executor. */
export async function executeViaController(
  apiBase: string,
  taskId: string,
  body: {
    backend?: string;
    prompt?: string;
    actor?: string;
    skill_slug?: string;
  },
): Promise<Record<string, unknown>> {
  const res = await fetch(`${apiBase}/api/company/tasks/${taskId}/execute`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  const json = await readJson(res);
  if (!res.ok) throw new Error(errorFromJson(json, res.statusText));
  return (asObject(json) ?? {}) as Record<string, unknown>;
}
