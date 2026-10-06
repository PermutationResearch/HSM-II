import { isStringValue, type JsonValue } from "@/app/lib/json-value";

/** The fixed scope vocabulary shared with the host CLI authorization lane. */
export const CLI_SCOPES = [
  "company_os:tasks",
  "company_os:memory",
  "company_os:customers",
  "company_os:connectors",
  "company_os:tools",
  "company_os:workspace_files",
  "company_os:validation",
] as const;

export type CliScope = (typeof CLI_SCOPES)[number];
const CLI_SCOPE_SET = new Set<string>(CLI_SCOPES);

function isCliScope(value: string): value is CliScope {
  return CLI_SCOPE_SET.has(value);
}

export function validateCliScopes(value: JsonValue | undefined): CliScope[] {
  const requested = Array.isArray(value) ? value : isStringValue(value) ? value.split(/[ ,]+/) : [];
  const normalized = [...new Set(requested.filter(isStringValue).map((item) => item.trim()).filter(Boolean))];
  if (normalized.length === 0 || normalized.some((scope) => !isCliScope(scope))) {
    throw new Error("One or more requested Company OS CLI scopes are invalid");
  }
  return normalized.filter(isCliScope);
}
