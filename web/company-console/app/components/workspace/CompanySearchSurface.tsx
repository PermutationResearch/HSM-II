"use client";

import { useEffect, useMemo, useState } from "react";
import { Search } from "lucide-react";
import { Input } from "@/app/components/ui/input";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import type { CompanySearchResult } from "@/app/lib/company-search";
import { WorkspacePagePattern } from "@/app/components/workspace/WorkspacePagePattern";
import { createWorkspaceRouteState } from "@/app/lib/workspace-page-contract";
import { CompanyRecords, loadCompanyRecords, type CompanyRecordResults } from "./CompanyRecords";

export function CompanySearchSurface() {
  const { companyId, companySession, companySelectionPending } = useWorkspace();
  const activeId = companySelectionPending ? null : companyId;
  return (
    <CompanySearch
      key={JSON.stringify([activeId, companySession])}
      companyId={activeId}
      signedIn={!!activeId && companySession?.companyId === activeId}
    />
  );
}

function CompanySearch({ companyId, signedIn }: { companyId: string | null; signedIn: boolean }) {
  const [query, setQuery] = useState("");
  const [results, setResults] = useState<CompanySearchResult[]>([]);
  const [loading, setLoading] = useState(false);
  const [records, setRecords] = useState<CompanyRecordResults | null>(null);
  const [recordsError, setRecordsError] = useState("");
  const question = query.trim();
  const asking = signedIn && question.length > 0 && Array.from(question).length <= 256;
  const searching = loading || (asking && !records && !recordsError);

  useEffect(() => {
    if (!companyId) return;
    const controller = new AbortController();
    const timer = window.setTimeout(async () => {
      setLoading(true);
      if (asking) {
        void loadCompanyRecords(companyId, question, controller.signal).then(
          (data) => {
            if (!controller.signal.aborted) setRecords(data);
          },
          (error) => {
            if (!controller.signal.aborted) {
              setRecordsError(
                error instanceof Error ? error.message : "Could not load linked records.",
              );
            }
          },
        );
      }
      try {
        const params = new URLSearchParams({ companyId, q: query, limit: "50" });
        const res = await fetch(`/api/company-search?${params.toString()}`, {
          signal: controller.signal,
        });
        // SAFETY: the company-search route owns the optional typed result collection; malformed JSON falls back to an empty result set.
        const json = (await res.json().catch(() => ({}))) as {
          company_id?: string;
          results?: CompanySearchResult[];
        };
        if (!controller.signal.aborted) {
          setResults(
            res.ok && json.company_id === companyId && Array.isArray(json.results)
              ? json.results
              : [],
          );
        }
      } catch {
        if (!controller.signal.aborted) setResults([]);
      } finally {
        if (!controller.signal.aborted) setLoading(false);
      }
    }, 140);
    return () => {
      controller.abort();
      window.clearTimeout(timer);
    };
  }, [companyId, query, asking, question]);

  const grouped = useMemo(() => {
    const map = new Map<string, CompanySearchResult[]>();
    for (const result of results) {
      const list = map.get(result.kind) ?? [];
      list.push(result);
      map.set(result.kind, list);
    }
    return [...map.entries()];
  }, [results]);

  const routeState = createWorkspaceRouteState({
    kind: !companyId ? "needs_input" : searching || recordsError ? "degraded" : "ready",
    label: !companyId
      ? "Needs company"
      : searching
        ? "Searching"
        : recordsError
          ? "Partial results"
          : "Ready",
    detail: !companyId
      ? "Select a company before searching its tasks, memory, routes, and runs."
      : query.trim()
        ? `${results.length} search result${results.length === 1 ? "" : "s"}${records ? ` · ${records.records.length} linked tasks` : ""}`
        : "Search is ready. Type to narrow the company graph.",
    primaryAction: {
      label: "Focus search",
      href: "#company-search-input",
      disabledReason: !companyId ? "Select a company first." : undefined,
    },
    requirements: [
      { label: "Company selected", met: !!companyId },
      {
        label: "Search API available",
        met: !!companyId,
        detail: "Falls back to route results when Company OS is degraded.",
      },
    ],
    evidence: [
      {
        label: "Grouped results",
        available: grouped.length > 0,
        detail: grouped.length
          ? `${grouped.length} result group${grouped.length === 1 ? "" : "s"}`
          : "No results shown yet.",
      },
      {
        label: "Route handoff",
        available: true,
        detail: "Results with links open the matching workspace surface.",
      },
    ],
    recovery: [
      {
        label: "Check system health",
        href: "/workspace/runtime",
        detail: "Use this if search stalls or returns only route fallbacks.",
      },
      {
        label: "Open tasks",
        href: "/workspace/issues",
        detail: "Use direct task navigation if search is unavailable.",
      },
    ],
  });

  return (
    <WorkspacePagePattern
      eyebrow="Command-K"
      title="Company search"
      description="Search tasks, agents, projects, goals, memory, run activity, connectors, routes, and recent searches from one surface."
      routeState={routeState}
    >
      {!companyId ? <p className="pc-page-desc">Select a company in the header.</p> : null}

      <div className="relative">
        <Search className="pointer-events-none absolute left-3 top-3 size-4 text-muted-foreground" />
        <Input
          id="company-search-input"
          value={query}
          onChange={(e) => {
            setQuery(e.target.value);
            setResults([]);
            setRecords(null);
            setRecordsError("");
          }}
          aria-label="Search company records"
          placeholder="Ask about a task, project, decision or document…"
          className="h-11 pl-10"
        />
      </div>

      <div className="space-y-4">
        {searching && (
          <p role="status" className="text-sm text-muted-foreground">
            Searching…
          </p>
        )}
        {companyId && !signedIn && question && (
          <p className="text-sm">Sign in to this company to search linked records.</p>
        )}
        {signedIn && question && !asking && (
          <p className="text-sm">Use 256 characters or fewer to search linked records.</p>
        )}
        {recordsError && (
          <p role="alert" className="text-sm text-negative">
            {recordsError}
          </p>
        )}
        {asking && records && <CompanyRecords data={records} />}
        {grouped.map(([kind, items]) => (
          <section key={kind} className="space-y-2">
            <div className="flex items-center gap-2">
              <h2 className="text-sm font-semibold capitalize">{kind.replace(/_/g, " ")}</h2>
              <Badge variant="outline">{items.length}</Badge>
            </div>
            <div className="grid gap-2">
              {items.map((result) => (
                <div
                  key={`${result.kind}-${result.id}`}
                  className="rounded-xl border border-admin-border bg-card p-4"
                >
                  <div className="flex flex-wrap items-start justify-between gap-3">
                    <div className="min-w-0 flex-1">
                      <p className="truncate text-sm font-medium">{result.title}</p>
                      <p className="mt-1 text-xs text-muted-foreground">
                        {result.subtitle || result.source}
                      </p>
                      {result.snippet ? (
                        <p className="mt-2 text-sm leading-relaxed text-muted-foreground">
                          {result.snippet}
                        </p>
                      ) : null}
                    </div>
                    {result.href ? (
                      <Button asChild size="sm" variant="outline">
                        <a href={result.href}>Open</a>
                      </Button>
                    ) : null}
                  </div>
                </div>
              ))}
            </div>
          </section>
        ))}
      </div>
    </WorkspacePagePattern>
  );
}
