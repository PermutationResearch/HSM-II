export type CompanyScopedResource = "runs" | "agents" | "workflows";

function encodeSegment(value: string): string {
  return encodeURIComponent(value);
}

function querySuffix(query?: URLSearchParams | string | null): string {
  if (!query) return "";
  const value = query instanceof URLSearchParams ? query.toString() : query.replace(/^\?/, "");
  return value ? `?${value}` : "";
}

export function companyScopedDetailHref(
  resource: CompanyScopedResource,
  companySlug: string,
  resourceId: string,
  query?: URLSearchParams | string | null,
): string {
  return `/workspace/companies/${encodeSegment(companySlug)}/${resource}/${encodeSegment(resourceId)}${querySuffix(query)}`;
}

export function companyScopedRunHref(
  companySlug: string,
  runId: string,
  query?: URLSearchParams | string | null,
): string {
  return companyScopedDetailHref("runs", companySlug, runId, query);
}

export function companyScopedAgentHref(
  companySlug: string,
  agentId: string,
  query?: URLSearchParams | string | null,
): string {
  return companyScopedDetailHref("agents", companySlug, agentId, query);
}

export function companyScopedWorkflowHref(
  companySlug: string,
  workflowId: string,
  query?: URLSearchParams | string | null,
): string {
  return companyScopedDetailHref("workflows", companySlug, workflowId, query);
}
