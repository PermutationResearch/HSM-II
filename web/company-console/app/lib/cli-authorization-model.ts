import { isRecordValue, isStringValue, type JsonObject } from "@/app/lib/json-value";

/** Pure state model for the CLI authorization pages (`/cli/authorize`, `/cli/device`). */

export const CLI_SCOPE_LABELS = [
  { label: "Tasks", scope: "company_os:tasks" },
  { label: "Memory", scope: "company_os:memory" },
  { label: "Customers", scope: "company_os:customers" },
  { label: "Connectors", scope: "company_os:connectors" },
  { label: "Tools", scope: "company_os:tools" },
  { label: "Workspace files", scope: "company_os:workspace_files" },
  { label: "Validation", scope: "company_os:validation" },
] as const;

export type CliCompanyRow = {
  id: string;
  slug: string;
  displayName: string;
  status: "eligible" | "role" | "pending";
  role: string | null;
};

export type CliStateId =
  | "S-LOADING" | "S-REQ-INVALID" | "S-SIGNIN" | "S-DEVICE-PROOF" | "S-DEVICE-NOT-AUTHORIZED"
  | "S-ROLE" | "S-NO-COMPANIES" | "S-READY" | "S-GRANTING" | "S-AUTHORIZED" | "S-DENIED-ROLE"
  | "S-DENIED-MEMBERSHIP" | "S-DENIED-DEVICE" | "S-DENIED" | "S-UNAVAILABLE" | "S-INVARIANT"
  | "S-FAILED" | "S-IN-PROGRESS" | "S-UNKNOWN" | "S-NET" | "S-EXPIRED" | "S-CODE-ENTRY";

export type CompanyChoice = { selected: CliCompanyRow | null; missing: string | null };

/** Outcome states the Next route may name; anything else falls back to HTTP class. */
const OUTCOME_STATES: CliStateId[] = [
  "S-REQ-INVALID", "S-SIGNIN", "S-DEVICE-PROOF", "S-DENIED-ROLE", "S-DENIED-MEMBERSHIP",
  "S-DENIED-DEVICE", "S-DENIED", "S-UNAVAILABLE", "S-INVARIANT", "S-FAILED", "S-IN-PROGRESS",
  "S-UNKNOWN", "S-EXPIRED",
];
const STATE_IDS = new Map<string, CliStateId>(OUTCOME_STATES.map((id): [string, CliStateId] => [id, id]));

/** Build the company picker rows from the device memberships projection. */
export function companyRows(projection: JsonObject | null): CliCompanyRow[] {
  const companies = Array.isArray(projection?.companies) ? projection.companies : [];
  const pending = Array.isArray(projection?.pending) ? projection.pending : [];
  const rows: CliCompanyRow[] = companies.flatMap((candidate) => {
    if (!isRecordValue(candidate) || !isStringValue(candidate.id) || !isStringValue(candidate.slug) || !isStringValue(candidate.display_name)) return [];
    const role = isStringValue(candidate.role) ? candidate.role : null;
    return [{
      id: candidate.id.toLowerCase(),
      slug: candidate.slug,
      displayName: candidate.display_name,
      status: role === "owner" || role === "admin" ? "eligible" as const : "role" as const,
      role,
    }];
  });
  for (const candidate of pending) {
    if (!isRecordValue(candidate) || !isStringValue(candidate.companyId) || !isStringValue(candidate.displayName)) continue;
    const id = candidate.companyId.toLowerCase();
    if (rows.some((row) => row.id === id)) continue;
    rows.push({ id, slug: "", displayName: candidate.displayName, status: "pending", role: null });
  }
  return rows;
}

/**
 * Default selection: the requested company when it is eligible, else the
 * first eligible row, else the requested row (to show its blocked state),
 * else the first row. `missing` names a requested company that is not listed.
 */
export function selectCompany(rows: CliCompanyRow[], requested: string | null): CompanyChoice {
  const wanted = requested?.trim().toLowerCase() || null;
  const match = wanted ? rows.find((row) => row.id === wanted || row.slug.toLowerCase() === wanted) ?? null : null;
  if (match?.status === "eligible") return { selected: match, missing: null };
  const firstEligible = rows.find((row) => row.status === "eligible") ?? null;
  // An unlisted requested company is shown by name as not authorized; the
  // picker still offers the other rows ("Choose another company").
  if (wanted && !match) return { selected: firstEligible ?? rows[0] ?? null, missing: requested };
  return { selected: firstEligible ?? match ?? rows[0] ?? null, missing: null };
}

/** Pre-grant state for a selected row. */
export function stateForRow(row: CliCompanyRow | null, rows: CliCompanyRow[], missing: string | null): CliStateId {
  if (missing) return "S-DEVICE-NOT-AUTHORIZED";
  if (rows.length === 0 || !row) return "S-NO-COMPANIES";
  if (row.status === "eligible") return "S-READY";
  if (row.status === "role") return "S-ROLE";
  return "S-DEVICE-NOT-AUTHORIZED";
}

/** Outcome state from the Next route's response; only an authorized intent with a receipt is success. */
export function stateForGrantResponse(status: number, body: JsonObject | null): CliStateId {
  if (body?.state === "authorized" && isStringValue(body.receipt_id) && status >= 200 && status < 300) return "S-AUTHORIZED";
  const known = STATE_IDS.get(isStringValue(body?.state) ? body.state : "");
  if (known) return known;
  if (status === 401) return "S-DEVICE-PROOF";
  if (status === 403) return "S-DENIED";
  if (status === 404 || status === 405) return "S-UNAVAILABLE";
  if (status === 409) return "S-INVARIANT";
  return status >= 500 ? "S-FAILED" : "S-UNKNOWN";
}

export function signInHref(pathAndQuery: string): string {
  return `/operator-login?next=${encodeURIComponent(pathAndQuery)}`;
}
