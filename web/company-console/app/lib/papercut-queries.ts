import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { companyOsUrl } from "./company-api-url";
import type {
  HsmPapercutCategory,
  HsmPapercutList,
  HsmPapercutOccurrence,
  HsmPapercutOccurrenceList,
  HsmPapercutRow,
  HsmPapercutSeverity,
  HsmPapercutStats,
  HsmPapercutStatus,
} from "./hsm-api-types";
import { getErrorMessage, readJsonObject } from "./hsm-query-utils";
import { isBooleanValue, isNumberValue, isStringValue, type JsonObject, type JsonValue } from "./json-value";
import { asObject } from "./runtime-contract";

const CATEGORIES = new Set(["dead-end", "broken-tool", "flaky-command", "friction", "other"]);
const SEVERITIES = new Set(["info", "low", "medium", "high", "critical"]);
const STATUSES = new Set(["open", "promoted", "resolved"]);
type PapercutBoundaryValue =
  | JsonValue
  | HsmPapercutRow
  | HsmPapercutStats
  | HsmPapercutOccurrence;

function hasStrings(object: JsonObject, fields: readonly string[]): boolean {
  return fields.every((field) => isStringValue(object[field]));
}

function hasOptionalStrings(object: JsonObject, fields: readonly string[]): boolean {
  return fields.every((field) => object[field] == null || isStringValue(object[field]));
}

function hasOptionalNumbers(object: JsonObject, fields: readonly string[]): boolean {
  return fields.every((field) => object[field] == null || isNumberValue(object[field]));
}

function isPapercutRow(value: PapercutBoundaryValue): value is HsmPapercutRow {
  const object = asObject(value);
  return object !== null &&
    hasStrings(object, ["id", "company_id", "fingerprint", "summary", "category", "severity", "status", "opened_by", "last_observed_by", "first_seen_at", "last_seen_at"]) &&
    hasOptionalStrings(object, ["latest_context", "latest_run_id", "latest_task_id", "latest_step_external_id", "latest_tool_call_id", "latest_tool_name", "promoted_task_id", "promoted_at", "promoted_by", "resolved_at", "resolved_by", "resolution_note"]) &&
    hasOptionalNumbers(object, ["latest_step_index"]) &&
    isNumberValue(object.occurrence_count) &&
    isStringValue(object.category) && CATEGORIES.has(object.category) &&
    isStringValue(object.severity) && SEVERITIES.has(object.severity) &&
    isStringValue(object.status) && STATUSES.has(object.status);
}

function isPapercutStats(value: PapercutBoundaryValue): value is HsmPapercutStats {
  const object = asObject(value);
  return object !== null && ["open", "recurring", "high_priority_open", "promoted", "occurrences"]
    .every((field) => isNumberValue(object[field]));
}

function isPapercutOccurrence(value: PapercutBoundaryValue): value is HsmPapercutOccurrence {
  const object = asObject(value);
  return object !== null &&
    hasStrings(object, ["id", "company_id", "papercut_id", "authenticated_actor", "summary", "category", "severity", "occurred_at"]) &&
    hasOptionalStrings(object, ["run_id", "task_id", "step_external_id", "tool_call_id", "tool_name", "context"]) &&
    hasOptionalNumbers(object, ["step_index"]) &&
    isStringValue(object.category) && CATEGORIES.has(object.category) &&
    isStringValue(object.severity) && SEVERITIES.has(object.severity);
}

function parseArray<T extends PapercutBoundaryValue>(
  value: JsonValue,
  guard: (candidate: PapercutBoundaryValue) => candidate is T,
): T[] {
  if (!Array.isArray(value)) return [];
  const parsed: T[] = [];
  for (const candidate of value) {
    if (guard(candidate)) parsed.push(candidate);
  }
  return parsed;
}

export type HsmPapercutFilters = {
  status?: "all" | HsmPapercutStatus;
  category?: "all" | HsmPapercutCategory;
  severity?: "all" | HsmPapercutSeverity;
  recurring?: boolean;
};

const queryRoot = (apiBase: string, companyId: string | null) =>
  ["hsm", "papercuts", apiBase, companyId] as const;

export function useHsmPapercuts(apiBase: string, companyId: string | null, filters: HsmPapercutFilters = {}) {
  const status = filters.status ?? "open";
  const category = filters.category ?? "all";
  const severity = filters.severity ?? "all";
  const recurring = filters.recurring ?? false;
  return useQuery({
    queryKey: [...queryRoot(apiBase, companyId), status, category, severity, recurring],
    queryFn: async (): Promise<HsmPapercutList> => {
      const query = new URLSearchParams();
      if (status !== "all") query.set("status", status);
      if (category !== "all") query.set("category", category);
      if (severity !== "all") query.set("severity", severity);
      if (recurring) query.set("recurring", "true");
      const suffix = query.size ? `?${query.toString()}` : "";
      const response = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/papercuts${suffix}`));
      const body = await readJsonObject(response);
      if (!response.ok) throw new Error(getErrorMessage(body, `papercuts ${response.status}`));
      if (!isPapercutStats(body.stats)) throw new Error("invalid papercut stats response");
      return { papercuts: parseArray(body.papercuts, isPapercutRow), stats: body.stats };
    },
    enabled: !!companyId,
    refetchInterval: 20_000,
  });
}

export function usePapercutOccurrences(
  apiBase: string,
  companyId: string | null,
  papercutId: string | null,
  occurrenceCount: number,
) {
  return useQuery({
    queryKey: [...queryRoot(apiBase, companyId), papercutId, "occurrences", occurrenceCount],
    queryFn: async (): Promise<HsmPapercutOccurrenceList> => {
      const response = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/papercuts/${encodeURIComponent(papercutId ?? "")}/occurrences?limit=500`));
      const body = await readJsonObject(response);
      if (!response.ok) throw new Error(getErrorMessage(body, `papercut occurrences ${response.status}`));
      if (!isNumberValue(body.total)) throw new Error("invalid papercut occurrence total");
      return { occurrences: parseArray(body.occurrences, isPapercutOccurrence), total: body.total };
    },
    enabled: !!companyId && !!papercutId,
  });
}

export function useResolvePapercut(apiBase: string, companyId: string) {
  const client = useQueryClient();
  return useMutation({
    mutationFn: async ({ papercutId, note }: { papercutId: string; note?: string }) => {
      const response = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/papercuts/${encodeURIComponent(papercutId)}/resolve`), {
        method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ note }),
      });
      const body = await readJsonObject(response);
      if (!response.ok) throw new Error(getErrorMessage(body, `resolve papercut ${response.status}`));
      return body;
    },
    onSuccess: () => void client.invalidateQueries({ queryKey: queryRoot(apiBase, companyId) }),
  });
}

export function usePromotePapercut(apiBase: string, companyId: string) {
  const client = useQueryClient();
  return useMutation({
    mutationFn: async ({ papercutId }: { papercutId: string }) => {
      const response = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/papercuts/${encodeURIComponent(papercutId)}/promote-task`), {
        method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({}),
      });
      const body = await readJsonObject(response);
      if (!response.ok) throw new Error(getErrorMessage(body, `promote papercut ${response.status}`));
      if (!isStringValue(body.task_id)) throw new Error("invalid papercut promotion response");
      return { taskId: body.task_id, alreadyPromoted: isBooleanValue(body.already_promoted) && body.already_promoted };
    },
    onSuccess: () => {
      void client.invalidateQueries({ queryKey: queryRoot(apiBase, companyId) });
      void client.invalidateQueries({ queryKey: ["hsm", "tasks", apiBase, companyId] });
    },
  });
}
