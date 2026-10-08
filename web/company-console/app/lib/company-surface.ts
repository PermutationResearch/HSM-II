import { isRecordValue, isStringValue, type JsonObject, type JsonValue } from "@/app/lib/json-value";
import { companyOsUrl } from "@/app/lib/company-api-url";

export const COMPANY_SURFACE_SCHEMA = "hsm.company_os.surface.v0";

type SurfaceBase = { key: string };
export type SurfaceNode =
  | (SurfaceBase & { type: "stack" | "row"; children: SurfaceNode[] })
  | (SurfaceBase & { type: "section"; title: string; children: SurfaceNode[] })
  | (SurfaceBase & { type: "text" | "markdown" | "diff"; text: string })
  | (SurfaceBase & { type: "badge"; label: string })
  | (SurfaceBase & { type: "kv"; entries: Array<{ label: string; value: string }> })
  | (SurfaceBase & { type: "table"; columns: string[]; rows: string[][] })
  | (SurfaceBase & { type: "code"; language?: string | null; text: string })
  | (SurfaceBase & { type: "artifactRef"; artifactId: string; label: string })
  | (SurfaceBase & { type: "resourceRef"; resourceId: string; label: string })
  | (SurfaceBase & { type: "actionRef"; actionId: string; label: string })
  | (SurfaceBase & { type: "input"; label: string; maxLength: number })
  | (SurfaceBase & {
      type: "workspaceRequest";
      operation: "open" | "split";
      resourceKind: "task" | "run";
      resourceId: string;
      label: string;
    })
  | (SurfaceBase & { type: "unsupported"; sourceType: string });

export type CompanySurfaceDocument = {
  id: string;
  companyId: string;
  owner: string;
  revision: number;
  lifecycle: "active" | "waiting" | "completed" | "archived";
  provenance: { kind: "agent" | "runtime" | "extension"; sourceId: string };
  createdAt: string;
  updatedAt: string;
  content: {
    schema: typeof COMPANY_SURFACE_SCHEMA;
    kind: string;
    title: string;
    runId?: string | null;
    taskId?: string | null;
    tree: SurfaceNode;
  };
};

function object(value: JsonValue | undefined): JsonObject | null {
  return isRecordValue(value) ? value : null;
}

function string(value: JsonValue | undefined): value is string {
  return isStringValue(value);
}

function uuid(value: JsonValue | undefined): value is string {
  return typeof value === "string"
    && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(value);
}

function stringArray(value: JsonValue | undefined): value is string[] {
  return Array.isArray(value) && value.every(string);
}

function node(value: JsonValue | undefined, keys: Set<string>, depth = 1): value is SurfaceNode {
  const item = object(value);
  if (!item || depth > 8 || keys.size >= 128 || !string(item.key) || !item.key
    || item.key.length > 64 || !string(item.type) || keys.has(item.key)) return false;
  keys.add(item.key);
  if (item.type === "stack" || item.type === "row" || item.type === "section") {
    if (item.type === "section" && !string(item.title)) return false;
    return Array.isArray(item.children) && item.children.every((child) => node(child, keys, depth + 1));
  }
  if (item.type === "text" || item.type === "markdown" || item.type === "diff" || item.type === "code") {
    return string(item.text) && (item.type !== "code"
      || item.language == null || string(item.language));
  }
  if (item.type === "badge") return string(item.label);
  if (item.type === "kv") return Array.isArray(item.entries) && item.entries.every((entry) => {
    const pair = object(entry);
    return pair && string(pair.label) && string(pair.value);
  });
  if (item.type === "table") {
    const columns = item.columns;
    return stringArray(columns) && Array.isArray(item.rows)
      && item.rows.every((row) => stringArray(row) && row.length === columns.length);
  }
  if (item.type === "artifactRef") return string(item.artifactId) && string(item.label);
  if (item.type === "resourceRef") return string(item.resourceId) && string(item.label);
  if (item.type === "actionRef") return string(item.actionId) && string(item.label);
  if (item.type === "input") return string(item.label)
    && Number.isSafeInteger(item.maxLength) && Number(item.maxLength) >= 1 && Number(item.maxLength) <= 4096;
  if (item.type === "workspaceRequest") {
    return (item.operation === "open" || item.operation === "split")
      && (item.resourceKind === "task" || item.resourceKind === "run")
      && uuid(item.resourceId)
      && string(item.label)
      && (item.operation !== "split" || item.resourceKind === "task");
  }
  // Preserve the enclosing document when a newer server introduces an
  // optional node. The unknown payload is discarded so it can never become
  // executable client behavior.
  const sourceType = item.type;
  item.type = "unsupported";
  item.sourceType = sourceType;
  return true;
}

export async function submitSurfaceInput(
  apiBase: string, companyId: string, surfaceId: string, revision: number,
  nodeKey: string, input: string, idempotencyKey: string,
): Promise<void> {
  const response = await fetch(companyOsUrl(apiBase,
    `/api/company/companies/${encodeURIComponent(companyId)}/surfaces/${encodeURIComponent(surfaceId)}/events`), {
    method: "POST", credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      idempotencyKey, expectedRevision: revision,
      eventType: "surface.submit", nodeKey, input,
    }),
  });
  const data: JsonValue = await response.json().catch(() => null);
  if (!response.ok) {
    const error = object(data)?.error;
    throw new Error(string(error) ? error : `Surface submit failed (${response.status})`);
  }
  const threadId = object(data)?.threadId;
  if (!string(threadId)) throw new Error("Surface submit did not return its AgentChat thread");
  const resume = await fetch(companyOsUrl(apiBase, `/api/company/companies/${encodeURIComponent(companyId)}/agent-chat`), {
    method: "POST", credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ operation: "obtain", thread_id: threadId, message: "" }),
  });
  if (!resume.ok) {
    const result: JsonValue = await resume.json().catch(() => null);
    const error = object(result)?.error;
    throw new Error(string(error) ? error : `AgentChat resume failed (${resume.status})`);
  }
}

export function parseCompanySurface<T>(value: T): CompanySurfaceDocument | null {
  if (!isRecordValue(value)) return null;
  const surface = object(value);
  const provenance = object(surface?.provenance);
  const content = object(surface?.content);
  if (!surface || !content || !provenance || content.schema !== COMPANY_SURFACE_SCHEMA
    || !string(surface.id) || !string(surface.companyId) || !string(surface.owner)
    || !Number.isSafeInteger(surface.revision) || Number(surface.revision) < 1
    || (surface.lifecycle !== "active" && surface.lifecycle !== "waiting"
      && surface.lifecycle !== "completed" && surface.lifecycle !== "archived")
    || (provenance.kind !== "agent" && provenance.kind !== "runtime" && provenance.kind !== "extension")
    || !string(provenance.sourceId) || !string(surface.createdAt) || !string(surface.updatedAt)
    || !string(content.kind) || !string(content.title)
    || (content.runId != null && !string(content.runId))
    || (content.taskId != null && !string(content.taskId))
    || !node(content.tree, new Set())) return null;
  return {
    id: surface.id, companyId: surface.companyId, owner: surface.owner,
    revision: Number(surface.revision), lifecycle: surface.lifecycle,
    provenance: { kind: provenance.kind, sourceId: provenance.sourceId },
    createdAt: surface.createdAt, updatedAt: surface.updatedAt,
    content: {
      schema: COMPANY_SURFACE_SCHEMA, kind: content.kind, title: content.title,
      runId: content.runId, taskId: content.taskId, tree: content.tree,
    },
  };
}

export async function fetchRunSurfaces(apiBase: string, companyId: string, runId: string): Promise<CompanySurfaceDocument[]> {
  const response = await fetch(companyOsUrl(
    apiBase,
    `/api/company/companies/${encodeURIComponent(companyId)}/surfaces?runId=${encodeURIComponent(runId)}&limit=50`,
  ), { credentials: "include" });
  const data: JsonValue = await response.json().catch(() => null);
  if (!response.ok) {
    const error = object(data)?.error;
    throw new Error(string(error) ? error : `Surface read failed (${response.status})`);
  }
  if (!Array.isArray(data)) throw new Error("Surface list response is invalid");
  const surfaces = data.map(parseCompanySurface);
  if (surfaces.some((surface) => !surface || surface.companyId !== companyId || surface.content.runId !== runId)) {
    throw new Error("Surface list contains an invalid company or run binding");
  }
  return surfaces.filter((surface): surface is CompanySurfaceDocument => surface !== null);
}
