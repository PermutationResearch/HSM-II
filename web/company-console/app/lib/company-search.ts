export type CompanySearchKind =
  | "task"
  | "agent"
  | "project"
  | "goal"
  | "memory"
  | "workspace_file"
  | "agent_run"
  | "activity"
  | "connector"
  | "route"
  | "recent";

export type CompanySearchResult = {
  id: string;
  kind: CompanySearchKind;
  title: string;
  subtitle?: string;
  snippet?: string;
  href?: string;
  score: number;
  source: string;
  updated_at?: string;
};

type SearchableRecord = {
  id?: unknown;
  title?: unknown;
  name?: unknown;
  display_name?: unknown;
  label?: unknown;
  state?: unknown;
  status?: unknown;
  kind?: unknown;
  description?: unknown;
  specification?: unknown;
  notes?: unknown;
  content?: unknown;
  summary?: unknown;
  body?: unknown;
  path?: unknown;
  file_path?: unknown;
  created_at?: unknown;
  updated_at?: unknown;
  run?: unknown;
};

export const COMPANY_SEARCH_ROUTES: CompanySearchResult[] = [
  { id: "route-dashboard", kind: "route", title: "Dashboard", subtitle: "Company overview", href: "/workspace/dashboard", score: 3, source: "routes" },
  { id: "route-tasks", kind: "route", title: "Tasks", subtitle: "Issues and delegated work", href: "/workspace/issues", score: 3, source: "routes" },
  { id: "route-approvals", kind: "route", title: "Inbox / approvals", subtitle: "Human-required gates", href: "/workspace/approvals", score: 3, source: "routes" },
  { id: "route-routines", kind: "route", title: "Routines", subtitle: "Routine runs, env, and history", href: "/workspace/routines", score: 3, source: "routes" },
  { id: "route-review", kind: "route", title: "Review", subtitle: "Workspace diff and worktree recovery", href: "/workspace/review", score: 3, source: "routes" },
  { id: "route-sync", kind: "route", title: "Sync", subtitle: "Import, export, and local-cloud activation", href: "/workspace/sync", score: 3, source: "routes" },
  { id: "route-notifications", kind: "route", title: "Notifications", subtitle: "Slack and Discord wiring", href: "/workspace/notifications", score: 3, source: "routes" },
  { id: "route-connectors", kind: "route", title: "Connectors", subtitle: "Credentials and plugin config", href: "/workspace/credentials", score: 3, source: "routes" },
  { id: "route-activity", kind: "route", title: "Activity", subtitle: "Intelligence and recent events", href: "/workspace/intelligence", score: 3, source: "routes" },
  { id: "route-trust", kind: "route", title: "Trust trail", subtitle: "Evidence, traces, and run history", href: "/workspace/trace", score: 3, source: "routes" },
  { id: "route-governance", kind: "route", title: "Governance", subtitle: "Principal tokens, scoped delegations, and enforcement policy", href: "/workspace/governance", score: 3, source: "routes" },
];

function text(v: unknown): string {
  return typeof v === "string" ? v.trim() : "";
}

function obj(v: unknown): Record<string, unknown> | null {
  return v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : null;
}

function collectText(record: SearchableRecord): string {
  const run = obj(record.run);
  return [
    text(record.title),
    text(record.name),
    text(record.display_name),
    text(record.label),
    text(record.state),
    text(record.status),
    text(record.kind),
    text(record.description),
    text(record.specification),
    text(record.notes),
    text(record.content),
    text(record.summary),
    text(record.body),
    text(record.path),
    text(record.file_path),
    run ? text(run.log_tail) : "",
  ]
    .filter(Boolean)
    .join("\n");
}

function firstTitle(record: SearchableRecord, fallback: string): string {
  return (
    text(record.title) ||
    text(record.name) ||
    text(record.display_name) ||
    text(record.label) ||
    text(record.path) ||
    text(record.file_path) ||
    fallback
  );
}

export function searchScore(query: string, haystack: string): number {
  const q = query.trim().toLowerCase();
  if (!q) return 1;
  const h = haystack.toLowerCase();
  if (h === q) return 100;
  if (h.startsWith(q)) return 70;
  if (h.includes(q)) return 45;
  const terms = q.split(/\s+/).filter(Boolean);
  if (terms.length === 0) return 1;
  const hits = terms.filter((term) => h.includes(term)).length;
  return hits === 0 ? 0 : 10 + hits * 8;
}

export function makeSnippet(query: string, haystack: string, max = 160): string | undefined {
  const normalized = haystack.replace(/\s+/g, " ").trim();
  if (!normalized) return undefined;
  const q = query.trim().toLowerCase();
  if (!q) return normalized.slice(0, max);
  const idx = normalized.toLowerCase().indexOf(q);
  if (idx < 0) return normalized.slice(0, max);
  const start = Math.max(0, idx - 50);
  const end = Math.min(normalized.length, idx + q.length + 90);
  return `${start > 0 ? "... " : ""}${normalized.slice(start, end)}${end < normalized.length ? " ..." : ""}`;
}

export function normalizeSearchRecords(input: {
  kind: CompanySearchKind;
  source: string;
  records: unknown[];
  query: string;
  hrefFor?: (record: SearchableRecord) => string | undefined;
}): CompanySearchResult[] {
  const results: CompanySearchResult[] = [];
  input.records.forEach((raw, index) => {
    const record = obj(raw) as SearchableRecord | null;
    if (!record) return;
    const body = collectText(record);
    const score = searchScore(input.query, body);
    if (score <= 0) return;
    const id = text(record.id) || `${input.source}-${index}`;
    const status = text(record.state) || text(record.status) || text(record.kind);
    results.push({
      id: `${input.kind}:${id}`,
      kind: input.kind,
      title: firstTitle(record, `${input.kind} ${index + 1}`),
      subtitle: status || input.source,
      snippet: makeSnippet(input.query, body),
      href: input.hrefFor?.(record),
      score,
      source: input.source,
      updated_at: text(record.updated_at) || text(record.created_at) || undefined,
    });
  });
  return results;
}

export function filterRouteResults(query: string): CompanySearchResult[] {
  return COMPANY_SEARCH_ROUTES.map((route) => ({
    ...route,
    score: searchScore(query, `${route.title} ${route.subtitle ?? ""} ${route.href ?? ""}`),
  })).filter((route) => route.score > 0 || !query.trim());
}

export function rankSearchResults(results: CompanySearchResult[], limit = 24): CompanySearchResult[] {
  return [...results]
    .sort((a, b) => {
      if (b.score !== a.score) return b.score - a.score;
      return a.title.localeCompare(b.title);
    })
    .slice(0, limit);
}
