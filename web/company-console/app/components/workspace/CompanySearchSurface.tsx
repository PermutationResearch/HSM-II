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

export function CompanySearchSurface() {
  const { companyId } = useWorkspace();
  const [query, setQuery] = useState("");
  const [results, setResults] = useState<CompanySearchResult[]>([]);
  const [loading, setLoading] = useState(false);

  useEffect(() => {
    if (!companyId) return;
    const controller = new AbortController();
    const timer = window.setTimeout(async () => {
      setLoading(true);
      try {
        const params = new URLSearchParams({ companyId, q: query, limit: "50" });
        const res = await fetch(`/api/company-search?${params.toString()}`, { signal: controller.signal });
        // SAFETY: the company-search route owns the optional typed result collection; malformed JSON falls back to an empty result set.
        const json = (await res.json().catch(() => ({}))) as { results?: CompanySearchResult[] };
        setResults(Array.isArray(json.results) ? json.results : []);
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
  }, [companyId, query]);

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
    kind: !companyId ? "needs_input" : loading ? "degraded" : "ready",
    label: !companyId ? "Needs company" : loading ? "Searching" : "Ready",
    detail: !companyId
      ? "Select a company before searching its tasks, memory, routes, and runs."
      : query.trim()
        ? `${results.length} result${results.length === 1 ? "" : "s"} for this query.`
        : "Search is ready. Type to narrow the company graph.",
    primaryAction: { label: "Focus search", href: "#company-search-input", disabledReason: !companyId ? "Select a company first." : undefined },
    requirements: [
      { label: "Company selected", met: !!companyId },
      { label: "Search API available", met: !!companyId, detail: "Falls back to route results when Company OS is degraded." },
    ],
    evidence: [
      { label: "Grouped results", available: grouped.length > 0, detail: grouped.length ? `${grouped.length} result group${grouped.length === 1 ? "" : "s"}` : "No results shown yet." },
      { label: "Route handoff", available: true, detail: "Results with links open the matching workspace surface." },
    ],
    recovery: [
      { label: "Check system health", href: "/workspace/runtime", detail: "Use this if search stalls or returns only route fallbacks." },
      { label: "Open tasks", href: "/workspace/issues", detail: "Use direct task navigation if search is unavailable." },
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
          onChange={(e) => setQuery(e.target.value)}
          placeholder="Search for a task, doc, agent, comment, memory, activity..."
          className="h-11 pl-10"
        />
      </div>

      <div className="space-y-4">
        {loading ? <p className="text-sm text-muted-foreground">Searching...</p> : null}
        {grouped.map(([kind, items]) => (
          <section key={kind} className="space-y-2">
            <div className="flex items-center gap-2">
              <h2 className="text-sm font-semibold capitalize">{kind.replace(/_/g, " ")}</h2>
              <Badge variant="outline">{items.length}</Badge>
            </div>
            <div className="grid gap-2">
              {items.map((result) => (
                <div key={`${result.kind}-${result.id}`} className="rounded-xl border border-admin-border bg-card p-4">
                  <div className="flex flex-wrap items-start justify-between gap-3">
                    <div className="min-w-0 flex-1">
                      <p className="truncate text-sm font-medium">{result.title}</p>
                      <p className="mt-1 text-xs text-muted-foreground">{result.subtitle || result.source}</p>
                      {result.snippet ? <p className="mt-2 text-sm leading-relaxed text-muted-foreground">{result.snippet}</p> : null}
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
