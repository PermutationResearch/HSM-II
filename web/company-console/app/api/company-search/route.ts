import { NextRequest, NextResponse } from "next/server";
import {
  filterRouteResults,
  rankSearchResults,
  type CompanySearchKind,
  type CompanySearchResult,
} from "@/app/lib/company-search";
import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");

// This route used to fan out to eight list endpoints and filter their results
// here in JavaScript. Those endpoints paginate — tasks at 100 rows, agents and
// memory at 200 — so search could only ever see the first page of each. On a
// company with 20,000 tasks that meant a query matching five of them returned
// nothing, and "nothing" is indistinguishable from "no such task" to whoever
// typed it.
//
// Matching now happens in Postgres against GIN indexes
// (`20260807130000__company_unified_search_indexes.sql`), behind a single
// upstream call. This file's remaining job is the part Postgres has no opinion
// about: console route suggestions, and shaping hits into the result contract
// the search page already renders.

/** Kinds the Postgres endpoint can answer. */
const BACKED_KINDS: CompanySearchKind[] = ["task", "agent", "project", "goal", "memory", "agent_run"];

/**
 * Kinds the console still has no Postgres search for. Reported in `unsearched`
 * rather than quietly omitted — the whole reason this route was rewritten is
 * that a partial answer presented as a complete one is the harmful case.
 */
const UNSEARCHED_KINDS: CompanySearchKind[] = ["workspace_file", "activity", "connector"];

const SOURCE_LABEL: Record<string, string> = {
  task: "tasks",
  agent: "agents",
  project: "projects",
  goal: "goals",
  memory: "memory",
  agent_run: "agent runs",
};

type UpstreamHit = {
  id?: unknown;
  kind?: unknown;
  title?: unknown;
  subtitle?: unknown;
  snippet?: unknown;
  href?: unknown;
  score?: unknown;
  updated_at?: unknown;
};

const str = (v: unknown): string | undefined =>
  typeof v === "string" && v.trim() !== "" ? v : undefined;

function toResult(hit: UpstreamHit): CompanySearchResult | null {
  const kind = str(hit.kind) as CompanySearchKind | undefined;
  const id = str(hit.id);
  const title = str(hit.title);
  if (!kind || !id) return null;
  return {
    id: `${kind}:${id}`,
    kind,
    title: title ?? `${kind} ${id.slice(0, 8)}`,
    subtitle: str(hit.subtitle) ?? SOURCE_LABEL[kind] ?? kind,
    snippet: str(hit.snippet),
    href: str(hit.href),
    score: typeof hit.score === "number" && Number.isFinite(hit.score) ? hit.score : 0,
    source: SOURCE_LABEL[kind] ?? kind,
    updated_at: str(hit.updated_at),
  };
}

export async function GET(req: NextRequest) {
  if (!verifyOperatorToken(req)) {
    return unauthorizedResponse("json");
  }

  const companyId = req.nextUrl.searchParams.get("companyId")?.trim();
  const q = req.nextUrl.searchParams.get("q")?.trim() ?? "";
  const limit = Math.min(
    50,
    Math.max(1, Number.parseInt(req.nextUrl.searchParams.get("limit") ?? "24", 10) || 24),
  );

  if (!companyId) {
    return NextResponse.json({ error: "companyId is required" }, { status: 400 });
  }

  // Route suggestions are a console concern and stay local — they match against
  // navigation targets, not ledger rows.
  const routeResults = filterRouteResults(q);

  const url =
    `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/search` +
    `?q=${encodeURIComponent(q)}&limit=${limit}`;

  let upstreamResults: CompanySearchResult[] = [];
  let upstreamReachable = true;
  try {
    const res = await fetch(url, { cache: "no-store" });
    if (!res.ok) {
      upstreamReachable = false;
    } else {
      const json = (await res.json().catch(() => null)) as { results?: unknown } | null;
      const hits = Array.isArray(json?.results) ? (json?.results as UpstreamHit[]) : [];
      upstreamResults = hits.map(toResult).filter((r): r is CompanySearchResult => r !== null);
    }
  } catch {
    upstreamReachable = false;
  }

  const results = rankSearchResults([...routeResults, ...upstreamResults], limit);

  return NextResponse.json({
    query: q,
    company_id: companyId,
    results,
    sources: BACKED_KINDS.map((k) => SOURCE_LABEL[k] ?? k),
    // A degraded answer says so. Previously an upstream failure produced an
    // empty array that read as "no matches".
    degraded: !upstreamReachable,
    unsearched: UNSEARCHED_KINDS,
  });
}
