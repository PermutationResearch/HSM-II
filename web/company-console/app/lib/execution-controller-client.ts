import { asArray, asObject } from "@/app/lib/runtime-contract";
import { isBooleanValue, isNumberValue, isStringValue, type JsonObject, type JsonValue } from "@/app/lib/json-value";

async function readJson(res: Response): Promise<JsonValue> {
  return res.json().catch(() => ({}));
}

function errorFromJson(json: JsonValue, fallback: string): string {
  const o = asObject(json);
  const e = o?.error;
  return isStringValue(e) && e.trim() ? e : fallback;
}

export type ExecutionEventRow = {
  seq: number;
  event_type: string;
  actor: string;
  payload: JsonObject;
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
      seq: isNumberValue(r.seq) ? r.seq : 0,
      event_type: isStringValue(r.event_type) ? r.event_type : "unknown",
      actor: isStringValue(r.actor) ? r.actor : "system",
      payload: asObject(r.payload) ?? {},
      created_at: isStringValue(r.created_at) ? r.created_at : undefined,
    };
  });
  const last = o?.last_seq;
  return {
    events,
    last_seq: isNumberValue(last) ? last : events.at(-1)?.seq ?? null,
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
      id: isStringValue(row.id) ? row.id : "unknown",
      label: isStringValue(row.label) ? row.label : "unknown",
      available: isBooleanValue(row.available) ? row.available : false,
    };
  });
  return { backends };
}

export async function dispatchTaskToGpuExecutor(
  apiBase: string,
  companyId: string,
  taskId: string,
): Promise<JsonObject> {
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
  return asObject(json) ?? {};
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
): Promise<JsonObject> {
  const res = await fetch(`${apiBase}/api/company/tasks/${taskId}/execute`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  const json = await readJson(res);
  if (!res.ok) throw new Error(errorFromJson(json, res.statusText));
  return asObject(json) ?? {};
}
