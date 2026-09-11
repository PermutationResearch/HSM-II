import { companyOsUrl } from "./company-api-url";
import { isJsonValue, isStringValue, type JsonValue } from "./json-value";
import { asObject } from "./runtime-contract";

export type DiagnosticSeverity = "error" | "warning" | "info" | "note";
export type DiagnosticStatus = "new" | "recurring" | "regressed" | "fixed";

export type DiagnosticPosition = { line: number; column: number };
export type DiagnosticSpan = {
  path: string;
  digest: string;
  start: DiagnosticPosition;
  end: DiagnosticPosition;
};

export type CompanyDiagnostic = {
  schema: "hsm.company_os.diagnostic.v1";
  id: string;
  fingerprint: string;
  producer: { name: string; version: string | null; rule_id: string };
  severity: DiagnosticSeverity;
  message: string;
  primary_span: DiagnosticSpan;
  related_spans: DiagnosticSpan[];
  help: string[];
  code_frame: { start_line: number; lines: string[] } | null;
  root_cause: { key: string; label: string } | null;
  explanation: {
    authority: "inferred";
    text: string;
    proposed_patch_ref: string | null;
  } | null;
  source: {
    workspace_ref: string;
    package: string;
    revision: string;
    digest: string;
    observed_at: string;
  };
  lifecycle: {
    status: DiagnosticStatus;
    first_seen_run_id: string;
    last_seen_run_id: string;
    fixed_in_run_id: string | null;
    occurrence_count: number;
  };
  links: {
    diagnostic_run_id: string;
    agent_run_id: string | null;
    task_id: string | null;
    receipt_ref: string | null;
    raw_output_ref: string;
  };
};

export type DiagnosticList = {
  schema: "hsm.company_os.diagnostic_list.v1";
  diagnostics: CompanyDiagnostic[];
  summary: { total: number; by_status: Partial<Record<DiagnosticStatus, number>> };
  facets: { producers: string[]; packages: string[] };
  limit: number;
};

export type DiagnosticFilters = {
  tool?: string;
  rule?: string;
  severity?: DiagnosticSeverity | "";
  package?: string;
  status?: DiagnosticStatus | "";
  taskId?: string;
};

async function readJson(response: Response): Promise<JsonValue> {
  const value: unknown = await response.json().catch(() => null);
  return isJsonValue(value) ? value : null;
}

function errorMessage(body: JsonValue, fallback: string): string {
  const message = asObject(body)?.message;
  return isStringValue(message) && message.trim() ? message : fallback;
}

export async function loadCompanyDiagnostics(
  apiBase: string,
  companyId: string,
  filters: DiagnosticFilters,
  signal?: AbortSignal,
): Promise<DiagnosticList> {
  const search = new URLSearchParams();
  if (filters.tool) search.set("tool", filters.tool);
  if (filters.rule) search.set("rule", filters.rule);
  if (filters.severity) search.set("severity", filters.severity);
  if (filters.package) search.set("package", filters.package);
  if (filters.status) search.set("status", filters.status);
  if (filters.taskId) search.set("task_id", filters.taskId);
  search.set("limit", "500");
  const response = await fetch(
    companyOsUrl(apiBase, `/api/company/companies/${encodeURIComponent(companyId)}/diagnostics?${search}`),
    { cache: "no-store", signal },
  );
  const body = await readJson(response);
  if (!response.ok) {
    throw new Error(errorMessage(body, `Diagnostic inbox returned ${response.status}`));
  }
  const envelope = asObject(body);
  if (!envelope) {
    throw new Error("Diagnostic inbox returned a non-object body");
  }
  // SAFETY: the Company OS diagnostics endpoint owns the hsm.company_os.diagnostic_list.v1 envelope (schemas/company_os_diagnostic.v1.json); `asObject` has already rejected non-object JSON at the response boundary.
  return envelope as DiagnosticList;
}
