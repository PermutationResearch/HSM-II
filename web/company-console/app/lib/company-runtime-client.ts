import type { HsmTaskRow } from "@/app/lib/hsm-api-types";
import { asArray, asObject, type AgentRunRecord } from "@/app/lib/runtime-contract";
import { isJsonValue, isStringValue, isNumberValue } from "@/app/lib/json-value";
import type { JsonValue } from "@/app/lib/json-value";

type ApiErrorContract = { error?: string };

async function readJson(res: Response): Promise<JsonValue> {
  const value = await res.json().catch(() => ({}));
  return isJsonValue(value) ? value : {};
}

function errorFromJson(json: JsonValue, fallback: string): string {
  const o = asObject(json);
  const e = o?.error;
  return isStringValue(e) && e.trim() ? e : fallback;
}

export async function getAgentRun(
  apiBase: string,
  companyId: string,
  runId: string,
): Promise<{ run: AgentRunRecord | null }> {
  const res = await fetch(`${apiBase}/api/company/companies/${companyId}/agent-runs/${runId}`);
  const json = await readJson(res);
  if (!res.ok) {
    throw new Error(errorFromJson(json, res.statusText));
  }
  const o = asObject(json);
  // SAFETY: the Company OS agent-run endpoint owns this envelope; `asObject` has already rejected non-object JSON at the response boundary.
  return { run: asObject(o?.run) as AgentRunRecord | null };
}

export async function listCompanyTasks(
  apiBase: string,
  companyId: string,
): Promise<{ tasks: HsmTaskRow[] }> {
  const res = await fetch(`${apiBase}/api/company/companies/${companyId}/tasks`);
  const json = await readJson(res);
  if (!res.ok) {
    throw new Error(errorFromJson(json, res.statusText));
  }
  const o = asObject(json);
  // SAFETY: the Company OS tasks endpoint owns this array contract; `asArray` has already rejected non-array JSON at the response boundary.
  return { tasks: asArray(o?.tasks) as HsmTaskRow[] };
}

export async function companyTaskExists(
  apiBase: string,
  companyId: string,
  taskId: string,
): Promise<boolean> {
  const res = await fetch(`${apiBase}/api/company/companies/${companyId}/tasks/${taskId}`, {
    cache: "no-store",
    credentials: "include",
  });
  if (res.status === 404) return false;
  const json = await readJson(res);
  if (!res.ok) throw new Error(errorFromJson(json, res.statusText));
  if (!asObject(asObject(json)?.task)) {
    throw new Error("Company OS returned an invalid task response");
  }
  return true;
}

export async function patchAgentRun<T extends object>(
  apiBase: string,
  companyId: string,
  runId: string,
  patch: T,
): Promise<void> {
  const res = await fetch(`${apiBase}/api/company/companies/${companyId}/agent-runs/${runId}`, {
    method: "PATCH",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(patch),
  });
  const json = await readJson(res);
  if (!res.ok) {
    throw new Error(errorFromJson(json, res.statusText));
  }
}

export async function postRunFeedback<T extends object>(
  apiBase: string,
  companyId: string,
  runId: string,
  payload: T,
): Promise<{ eventId?: string }> {
  const res = await fetch(
    `${apiBase}/api/company/companies/${companyId}/agent-runs/${runId}/feedback`,
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
    },
  );
  const json = await readJson(res);
  if (!res.ok) {
    throw new Error(errorFromJson(json, res.statusText));
  }
  const o = asObject(json);
  const event = asObject(o?.event);
  return { eventId: isStringValue(event?.id) ? event.id : undefined };
}

export async function promoteRunFeedbackToTask<T extends object>(
  apiBase: string,
  companyId: string,
  runId: string,
  eventId: string,
  payload: T,
): Promise<{ taskId?: string; taskTitle?: string }> {
  const res = await fetch(
    `${apiBase}/api/company/companies/${companyId}/agent-runs/${runId}/feedback/${eventId}/promote-task`,
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
    },
  );
  const json = await readJson(res);
  if (!res.ok) {
    throw new Error(errorFromJson(json, res.statusText));
  }
  const o = asObject(json);
  const task = asObject(o?.task);
  return {
    taskId: isStringValue(task?.id) ? task.id : undefined,
    taskTitle: isStringValue(task?.title) ? task.title : undefined,
  };
}

export async function markTaskRequiresHuman<T extends object>(
  apiBase: string,
  taskId: string,
  payload: T,
): Promise<void> {
  const res = await fetch(`${apiBase}/api/company/tasks/${taskId}/requires-human`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(payload),
  });
  const json = await readJson(res);
  if (!res.ok) {
    throw new Error(errorFromJson(json, res.statusText));
  }
}

export async function postTaskStigmergicNote<T extends object>(
  apiBase: string,
  taskId: string,
  payload: T,
): Promise<{ context_notes?: JsonValue }> {
  const res = await fetch(`${apiBase}/api/company/tasks/${taskId}/stigmergic-note`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(payload),
  });
  const json = await readJson(res);
  if (!res.ok) {
    throw new Error(errorFromJson(json, res.statusText));
  }
  const o = asObject(json);
  return { context_notes: o?.context_notes };
}

/** Reconcile an ambiguous create using the persisted intent label, never the task title. */
export async function findTaskByIntent(
  apiBase: string,
  companyId: string,
  label: string,
  signal: AbortSignal,
) {
  let offset = 0;
  for (;;) {
    const response = await fetch(
      `${apiBase}/api/company/companies/${companyId}/tasks?limit=500&offset=${offset}`,
      {
        cache: "no-store",
        credentials: "include",
        signal,
      },
    );
    const page = asObject(await readJson(response));
    if (!response.ok || !Array.isArray(page?.tasks)) {
      throw new Error("Could not check whether the task was created. Retry to check again.");
    }
    for (const row of page.tasks) {
      const task = asObject(row);
      const refs = task?.capability_refs;
      if (
        task?.company_id === companyId &&
        isStringValue(task.id) &&
        Array.isArray(refs) &&
        refs.some((ref) => asObject(ref)?.kind === "label" && asObject(ref)?.ref === label)
      )
        return task.id;
    }
    const next = page.next_offset;
    if (next === null) return null;
    if (!isNumberValue(next) || !Number.isInteger(next) || next <= offset) {
      throw new Error("Task lookup returned an incomplete page.");
    }
    offset = next;
  }
}

export async function createCompanyTask<T extends object>(
  apiBase: string,
  companyId: string,
  payload: T,
  idempotencyKey?: string,
): Promise<{ taskId?: string }> {
  const headers = new Headers({ "Content-Type": "application/json" });
  if (idempotencyKey) headers.set("Idempotency-Key", idempotencyKey);
  const res = await fetch(`${apiBase}/api/company/companies/${companyId}/tasks`, {
    method: "POST",
    headers,
    body: JSON.stringify(payload),
  });
  const json = await readJson(res);
  if (!res.ok) {
    throw new Error(errorFromJson(json, res.statusText));
  }
  const o = asObject(json);
  const task = asObject(o?.task);
  return { taskId: isStringValue(task?.id) ? task.id : undefined };
}

export async function callResumeRun(payload: {
  companyId: string;
  runId: string;
  taskId: string;
  persona: string;
}): Promise<{
  run_id?: string;
  status?: string;
  execution_mode?: string;
  execution_verified?: boolean;
}> {
  const res = await fetch("/api/agent-runs/resume", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(payload),
  });
  const json = await readJson(res);
  if (!res.ok) {
    throw new Error(errorFromJson(json, res.statusText));
  }
  const o = asObject(json);
  return {
    run_id: isStringValue(o?.run_id) ? o.run_id : undefined,
    status: isStringValue(o?.status) ? o.status : undefined,
    execution_mode: isStringValue(o?.execution_mode) ? o.execution_mode : undefined,
    execution_verified: o?.execution_verified === true,
  };
}

export function ensureOk(json: JsonValue): asserts json is { ok: true } & ApiErrorContract {
  const o = asObject(json);
  if (!o || o.ok !== true) {
    throw new Error(errorFromJson(json, "Request failed"));
  }
}

export async function callResolveRunInteraction(payload: {
  companyId: string;
  runId: string;
  interaction: {
    kind: "approval" | "elicitation";
    resume_token: string;
    tool_name?: string;
    call_id?: string | null;
    message?: string;
  };
  action: "approve" | "reject" | "respond";
  responseText?: string;
}): Promise<{ ok: boolean; loop_state?: string; pending_interactions?: unknown[] }> {
  const res = await fetch("/api/agent-runs/interaction", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(payload),
  });
  const json = await readJson(res);
  if (!res.ok) {
    throw new Error(errorFromJson(json, res.statusText));
  }
  const o = asObject(json);
  return {
    ok: o?.ok === true,
    loop_state: isStringValue(o?.loop_state) ? o.loop_state : undefined,
    pending_interactions: Array.isArray(o?.pending_interactions)
      ? o.pending_interactions
      : undefined,
  };
}
