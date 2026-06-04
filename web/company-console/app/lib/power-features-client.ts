import { asArray, asObject } from "@/app/lib/runtime-contract";

type ApiErrorShape = { error?: string; set?: string; local_fallback?: string };

async function readJson(res: Response): Promise<unknown> {
  return res.json().catch(() => ({}));
}

function errorFromJson(json: unknown, fallback: string): string {
  const o = asObject(json);
  const e = o?.error;
  return typeof e === "string" && e.trim() ? e : fallback;
}

export type SnapshotRow = {
  id?: string;
  workflow?: string;
  source_system?: string;
  version?: number;
  hash?: string;
  created_at?: string;
  golden_labels?: unknown;
  dom_summary?: string | null;
  state?: unknown;
};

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
    snapshots: asArray(o?.snapshots) as SnapshotRow[],
    count: typeof o?.count === "number" ? o.count : 0,
  };
}

export async function getSnapshotReplay(
  apiBase: string,
  companyId: string,
  snapshotId: string,
): Promise<Record<string, unknown>> {
  const res = await fetch(
    `${apiBase}/api/company/companies/${companyId}/snapshots/${snapshotId}/replay`,
  );
  const json = await readJson(res);
  if (!res.ok) throw new Error(errorFromJson(json, res.statusText));
  return (asObject(json) ?? {}) as Record<string, unknown>;
}

export async function createSnapshot(
  apiBase: string,
  companyId: string,
  body: Record<string, unknown>,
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
  return (snap ?? o ?? {}) as SnapshotRow;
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

export async function listPromotionExperiments(
  apiBase: string,
  companyId: string,
): Promise<{ experiments: PromotionExperimentRow[] }> {
  const res = await fetch(`${apiBase}/api/company/companies/${companyId}/promotion-experiments`);
  const json = await readJson(res);
  if (!res.ok) throw new Error(errorFromJson(json, res.statusText));
  const o = asObject(json);
  return { experiments: asArray(o?.experiments) as PromotionExperimentRow[] };
}

export async function promoteExperiment(
  apiBase: string,
  companyId: string,
  experimentId: string,
  body: Record<string, unknown>,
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
  body: Record<string, unknown>,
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
  body: Record<string, unknown>,
): Promise<GepaOptimizeResult> {
  const res = await fetch(`${apiBase}/api/company/companies/${companyId}/gepa/optimize`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  const json = await readJson(res);
  if (!res.ok) {
    const err = asObject(json) as ApiErrorShape | null;
    return {
      ok: false,
      error: err?.error ?? res.statusText,
      set: err?.set,
      local_fallback: err?.local_fallback,
    };
  }
  return (asObject(json) ?? { ok: true }) as GepaOptimizeResult;
}

export type MemoryRow = {
  id?: string;
  title?: string;
  body?: string;
  artifact_type?: string;
  created_at?: string;
  tags?: string[];
};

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
  return { entries: asArray(o?.entries) as MemoryRow[] };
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
  return { taskId: typeof task?.id === "string" ? task.id : undefined };
}
