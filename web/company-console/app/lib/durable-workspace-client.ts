import { companyOsUrl } from "./company-api-url";
import {
  buildRoutinePayload,
  type CompanyRoutine,
  type CompanyRoutineRun,
  type RoutineDraft,
} from "./durable-workspace-surfaces";
import { isJsonValue, isRecordValue, isStringValue } from "./json-value";

type FetchLike = typeof fetch;

async function requestJson<T>(fetchImpl: FetchLike, url: string, init?: RequestInit): Promise<T> {
  const response = await fetchImpl(url, init);
  const raw = await response.json().catch(() => ({}));
  const body = isJsonValue(raw) && isRecordValue(raw) ? raw : {};
  if (!response.ok) {
    throw new Error(isStringValue(body.error) ? body.error : `Company OS request failed (${response.status})`);
  }
  // SAFETY: each caller supplies the endpoint-owned response contract after this JSON-object boundary check.
  return body as T;
}

function routineRoot(apiBase: string, companyId: string): string {
  return companyOsUrl(
    apiBase,
    `/api/company/companies/${encodeURIComponent(companyId)}/routines`,
  );
}

export async function listCompanyRoutines(
  apiBase: string,
  companyId: string,
  fetchImpl: FetchLike = fetch,
): Promise<CompanyRoutine[]> {
  const body = await requestJson<{ routines?: CompanyRoutine[] }>(fetchImpl, routineRoot(apiBase, companyId));
  return Array.isArray(body.routines) ? body.routines : [];
}

export async function persistCompanyRoutine(
  apiBase: string,
  companyId: string,
  draft: RoutineDraft,
  fetchImpl: FetchLike = fetch,
): Promise<string> {
  const body = await requestJson<{ routine_id?: string }>(fetchImpl, routineRoot(apiBase, companyId), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(buildRoutinePayload(draft)),
  });
  if (!body.routine_id) throw new Error("Routine API did not return a durable routine id");
  return body.routine_id;
}

export async function listCompanyRoutineRuns(
  apiBase: string,
  companyId: string,
  routineId: string,
  fetchImpl: FetchLike = fetch,
): Promise<CompanyRoutineRun[]> {
  const url = `${routineRoot(apiBase, companyId)}/${encodeURIComponent(routineId)}/runs`;
  const body = await requestJson<{ runs?: CompanyRoutineRun[] }>(fetchImpl, url);
  return Array.isArray(body.runs) ? body.runs : [];
}

export async function createCompanyRoutineRun(
  apiBase: string,
  companyId: string,
  routineId: string,
  coalescingKey: string,
  fetchImpl: FetchLike = fetch,
): Promise<{ routine_run_id: string; status: string }> {
  const url = `${routineRoot(apiBase, companyId)}/${encodeURIComponent(routineId)}/runs`;
  const body = await requestJson<{ routine_run_id?: string; status?: string }>(fetchImpl, url, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ coalescingKey: coalescingKey.trim() || undefined }),
  });
  if (!body.routine_run_id) throw new Error("Routine API did not return a durable run id");
  return { routine_run_id: body.routine_run_id, status: body.status ?? "unknown" };
}
