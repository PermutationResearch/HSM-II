import { NextRequest, NextResponse } from "next/server";
import {
  filterRouteResults,
  normalizeSearchRecords,
  rankSearchResults,
  type CompanySearchKind,
  type CompanySearchResult,
} from "@/app/lib/company-search";
import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");

type FetchSpec = {
  kind: CompanySearchKind;
  source: string;
  path: string;
  arrayKeys: string[];
  hrefFor?: (record: Record<string, unknown>) => string | undefined;
};

const SEARCH_SOURCES: FetchSpec[] = [
  {
    kind: "task",
    source: "tasks",
    path: "tasks",
    arrayKeys: ["tasks"],
    hrefFor: () => "/workspace/issues",
  },
  {
    kind: "agent",
    source: "agents",
    path: "agents",
    arrayKeys: ["agents"],
    hrefFor: (r) => (typeof r.id === "string" ? `/workspace/agents/${r.id}` : "/workspace/agents"),
  },
  {
    kind: "project",
    source: "projects",
    path: "projects",
    arrayKeys: ["projects"],
    hrefFor: () => "/workspace/issues",
  },
  {
    kind: "goal",
    source: "goals",
    path: "goals",
    arrayKeys: ["goals"],
    hrefFor: () => "/workspace/intelligence",
  },
  {
    kind: "memory",
    source: "memory",
    path: "memory",
    arrayKeys: ["memory", "entries", "items"],
    hrefFor: () => "/workspace/graph",
  },
  {
    kind: "agent_run",
    source: "agent runs",
    path: "agent-runs",
    arrayKeys: ["runs", "agent_runs"],
    hrefFor: () => "/workspace/trace",
  },
  {
    kind: "connector",
    source: "connectors",
    path: "connectors/accounts",
    arrayKeys: ["accounts", "connector_accounts"],
    hrefFor: () => "/workspace/credentials",
  },
  {
    kind: "activity",
    source: "triggers",
    path: "triggers/subscriptions",
    arrayKeys: ["subscriptions", "triggers"],
    hrefFor: () => "/workspace/automations",
  },
];

function asObject(v: unknown): Record<string, unknown> {
  return v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : {};
}

function asArray(v: unknown): unknown[] {
  return Array.isArray(v) ? v : [];
}

async function fetchJson(path: string): Promise<Record<string, unknown> | null> {
  try {
    const res = await fetch(`${UPSTREAM}${path}`, { cache: "no-store" });
    if (!res.ok) return null;
    return asObject(await res.json().catch(() => ({})));
  } catch {
    return null;
  }
}

function firstArray(json: Record<string, unknown> | null, keys: string[]): unknown[] {
  if (!json) return [];
  for (const key of keys) {
    const arr = asArray(json[key]);
    if (arr.length > 0) return arr;
  }
  return [];
}

export async function GET(req: NextRequest) {
  if (!verifyOperatorToken(req)) {
    return unauthorizedResponse("json");
  }

  const companyId = req.nextUrl.searchParams.get("companyId")?.trim();
  const q = req.nextUrl.searchParams.get("q")?.trim() ?? "";
  const limit = Math.min(50, Math.max(1, Number.parseInt(req.nextUrl.searchParams.get("limit") ?? "24", 10) || 24));

  if (!companyId) {
    return NextResponse.json({ error: "companyId is required" }, { status: 400 });
  }

  const routeResults = filterRouteResults(q);
  const sourceResults = await Promise.all(
    SEARCH_SOURCES.map(async (source) => {
      const json = await fetchJson(`/api/company/companies/${encodeURIComponent(companyId)}/${source.path}`);
      const records = firstArray(json, source.arrayKeys);
      return normalizeSearchRecords({
        kind: source.kind,
        source: source.source,
        records,
        query: q,
        hrefFor: source.hrefFor,
      });
    }),
  );

  const results: CompanySearchResult[] = rankSearchResults([...routeResults, ...sourceResults.flat()], limit);
  return NextResponse.json({
    query: q,
    company_id: companyId,
    results,
    sources: SEARCH_SOURCES.map((s) => s.source),
  });
}
