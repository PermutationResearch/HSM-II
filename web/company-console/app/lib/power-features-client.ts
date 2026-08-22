import { asObject } from "@/app/lib/runtime-contract";
import {
  isBooleanValue,
  isJsonValue,
  isNumberValue,
  isStringValue,
  type JsonObject,
  type JsonValue,
} from "@/app/lib/json-value";

async function readJson(res: Response): Promise<JsonValue> {
  const value = await res.json().catch(() => ({}));
  return isJsonValue(value) ? value : {};
}

function errorFromJson(json: JsonValue, fallback: string): string {
  const o = asObject(json);
  const e = o?.error;
  return isStringValue(e) && e.trim() ? e : fallback;
}

export type SnapshotRow = {
  id?: string;
  workflow?: string;
  source_system?: string;
  version?: number;
  hash?: string;
  created_at?: string;
  golden_labels?: JsonValue;
  dom_summary?: string | null;
  state?: JsonValue;
};

function parseSnapshotRow(value: JsonValue): SnapshotRow | null {
  const row = asObject(value);
  if (!row) return null;
  const domSummary = isStringValue(row.dom_summary)
    ? row.dom_summary
    : row.dom_summary === null
      ? null
      : undefined;
  return {
    id: isStringValue(row.id) ? row.id : undefined,
    workflow: isStringValue(row.workflow) ? row.workflow : undefined,
    source_system: isStringValue(row.source_system) ? row.source_system : undefined,
    version: isNumberValue(row.version) ? row.version : undefined,
    hash: isStringValue(row.hash) ? row.hash : undefined,
    created_at: isStringValue(row.created_at) ? row.created_at : undefined,
    golden_labels: row.golden_labels,
    dom_summary: domSummary,
    state: row.state,
  };
}

function parseRows<T>(value: JsonValue | undefined, parse: (item: JsonValue) => T | null): T[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((item) => {
    const parsed = parse(item);
    return parsed ? [parsed] : [];
  });
}

export async function listSnapshots(
  apiBase: string,
  companyId: string,
  query?: Record<string, string | number | undefined>,
): Promise<{ snapshots: SnapshotRow[]; count: number }> {
  const sp = new URLSearchParams();
  if (query) {
    for (const [k, v] of Object.entries(query)) {
      if (v != null && String(v).length > 0) sp.set(k, String(v));
    }
  }
  const qs = sp.toString();
  const res = await fetch(
    `${apiBase}/api/company/companies/${companyId}/snapshots${qs ? `?${qs}` : ""}`,
  );
  const json = await readJson(res);
  if (!res.ok) throw new Error(errorFromJson(json, res.statusText));
  const o = asObject(json);
  return {
    snapshots: parseRows(o?.snapshots, parseSnapshotRow),
    count: isNumberValue(o?.count) ? o.count : 0,
  };
}

export async function getSnapshotReplay(
  apiBase: string,
  companyId: string,
  snapshotId: string,
): Promise<JsonObject> {
  const res = await fetch(
    `${apiBase}/api/company/companies/${companyId}/snapshots/${snapshotId}/replay`,
  );
  const json = await readJson(res);
  if (!res.ok) throw new Error(errorFromJson(json, res.statusText));
  return asObject(json) ?? {};
}

export async function createSnapshot(
  apiBase: string,
  companyId: string,
  body: JsonObject,
): Promise<SnapshotRow> {
  const res = await fetch(`${apiBase}/api/company/companies/${companyId}/snapshots`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  const json = await readJson(res);
  if (!res.ok) throw new Error(errorFromJson(json, res.statusText));
  const o = asObject(json);
  const snap = asObject(o?.snapshot);
  return parseSnapshotRow(snap ?? o ?? {}) ?? {};
}

export type PromotionExperimentRow = {
  id?: string;
  candidate_slug?: string;
  candidate_version?: string;
  baseline_version?: string;
  status?: string;
  metrics?: unknown;
  decision?: unknown;
  created_at?: string;
  promoted_at?: string | null;
  rolled_back_at?: string | null;
};

function parsePromotionExperimentRow(value: JsonValue): PromotionExperimentRow | null {
  const row = asObject(value);
  if (!row) return null;
  return {
    id: isStringValue(row.id) ? row.id : undefined,
    candidate_slug: isStringValue(row.candidate_slug) ? row.candidate_slug : undefined,
    candidate_version: isStringValue(row.candidate_version) ? row.candidate_version : undefined,
    baseline_version: isStringValue(row.baseline_version) ? row.baseline_version : undefined,
    status: isStringValue(row.status) ? row.status : undefined,
    metrics: row.metrics,
    decision: row.decision,
    created_at: isStringValue(row.created_at) ? row.created_at : undefined,
    promoted_at:
      isStringValue(row.promoted_at) || row.promoted_at === null ? row.promoted_at : undefined,
    rolled_back_at:
      isStringValue(row.rolled_back_at) || row.rolled_back_at === null ? row.rolled_back_at : undefined,
  };
}

export async function listPromotionExperiments(
  apiBase: string,
  companyId: string,
): Promise<{ experiments: PromotionExperimentRow[] }> {
  const res = await fetch(`${apiBase}/api/company/companies/${companyId}/promotion-experiments`);
  const json = await readJson(res);
  if (!res.ok) throw new Error(errorFromJson(json, res.statusText));
  const o = asObject(json);
  return { experiments: parseRows(o?.experiments, parsePromotionExperimentRow) };
}

export async function promoteExperiment(
  apiBase: string,
  companyId: string,
  experimentId: string,
  body: JsonObject,
): Promise<void> {
  const res = await fetch(
    `${apiBase}/api/company/companies/${companyId}/promotion-experiments/${experimentId}/promote`,
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    },
  );
  const json = await readJson(res);
  if (!res.ok) throw new Error(errorFromJson(json, res.statusText));
}

export async function rollbackExperiment(
  apiBase: string,
  companyId: string,
  experimentId: string,
  body: JsonObject,
): Promise<void> {
  const res = await fetch(
    `${apiBase}/api/company/companies/${companyId}/promotion-experiments/${experimentId}/rollback`,
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    },
  );
  const json = await readJson(res);
  if (!res.ok) throw new Error(errorFromJson(json, res.statusText));
}

export type GepaOptimizeResult = {
  ok?: boolean;
  optimized?: unknown;
  error?: string;
  set?: string;
  local_fallback?: string;
};

export async function optimizeGepa(
  apiBase: string,
  companyId: string,
  body: JsonObject,
): Promise<GepaOptimizeResult> {
  const res = await fetch(`${apiBase}/api/company/companies/${companyId}/gepa/optimize`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  const json = await readJson(res);
  if (!res.ok) {
    const err = asObject(json);
    return {
      ok: false,
      error: isStringValue(err?.error) ? err.error : res.statusText,
      set: isStringValue(err?.set) ? err.set : undefined,
      local_fallback: isStringValue(err?.local_fallback) ? err.local_fallback : undefined,
    };
  }
  const result = asObject(json);
  if (!result) return { ok: true };
  const parsed: GepaOptimizeResult = {};
  if (isBooleanValue(result.ok)) parsed.ok = result.ok;
  if (result.optimized !== undefined) parsed.optimized = result.optimized;
  if (isStringValue(result.error)) parsed.error = result.error;
  if (isStringValue(result.set)) parsed.set = result.set;
  if (isStringValue(result.local_fallback)) parsed.local_fallback = result.local_fallback;
  return parsed;
}

export type MemoryRow = {
  id?: string;
  title?: string;
  body?: string;
  artifact_type?: string;
  created_at?: string;
  tags?: string[];
};

function parseMemoryRow(value: JsonValue): MemoryRow | null {
  const row = asObject(value);
  if (!row) return null;
  const tags = Array.isArray(row.tags) ? row.tags.filter(isStringValue) : undefined;
  return {
    id: isStringValue(row.id) ? row.id : undefined,
    title: isStringValue(row.title) ? row.title : undefined,
    body: isStringValue(row.body) ? row.body : undefined,
    artifact_type: isStringValue(row.artifact_type) ? row.artifact_type : undefined,
    created_at: isStringValue(row.created_at) ? row.created_at : undefined,
    tags,
  };
}

export async function listMemoryArtifacts(
  apiBase: string,
  companyId: string,
  artifactType?: string,
): Promise<{ entries: MemoryRow[] }> {
  const sp = new URLSearchParams({ limit: "100" });
  if (artifactType) sp.set("artifact_type", artifactType);
  const res = await fetch(`${apiBase}/api/company/companies/${companyId}/memory?${sp}`);
  const json = await readJson(res);
  if (!res.ok) throw new Error(errorFromJson(json, res.statusText));
  const o = asObject(json);
  return { entries: parseRows(o?.entries, parseMemoryRow) };
}

export async function createCompanyTaskFromPlan(
  apiBase: string,
  companyId: string,
  title: string,
  body: string,
): Promise<{ taskId?: string }> {
  const res = await fetch(`${apiBase}/api/company/companies/${companyId}/tasks`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ title, description: body, priority: "medium" }),
  });
  const json = await readJson(res);
  if (!res.ok) throw new Error(errorFromJson(json, res.statusText));
  const o = asObject(json);
  const task = asObject(o?.task);
  return { taskId: isStringValue(task?.id) ? task.id : undefined };
}
