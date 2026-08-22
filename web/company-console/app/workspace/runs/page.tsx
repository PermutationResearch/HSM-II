"use client";

import Link from "next/link";
import { useQuery } from "@tanstack/react-query";
import { Badge } from "@/app/components/ui/badge";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { Skeleton } from "@/app/components/ui/skeleton";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { WorkspacePagePattern } from "@/app/components/workspace/WorkspacePagePattern";
import { companyOsUrl } from "@/app/lib/company-api-url";
import { asArray, asObject, type AgentRunRecord } from "@/app/lib/runtime-contract";
import { buildVerifiedTaskRun } from "@/app/lib/verified-task-run";
import { createWorkspaceRouteState } from "@/app/lib/workspace-page-contract";
import { RunGridChart } from "@/app/components/console/RunTimelineChart";
import type { RunGridRunInput } from "@/app/lib/run-timeline-model";
import { companyScopedRunHref } from "@/app/lib/company-scoped-routes";

export default function WorkspaceVerifiedRunsPage() {
  const { apiBase, companyId, companies } = useWorkspace();
  const companySlug = companies.find((company) => company.id === companyId)?.slug;
  const runsQuery = useQuery({
    queryKey: ["hsm", "verified-runs-index", apiBase, companyId],
    enabled: !!companyId,
    queryFn: async () => {
      const res = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/agent-runs?limit=50`));
      const json = await res.json().catch(() => ({}));
      if (!res.ok) throw new Error(String(asObject(json)?.error ?? res.statusText));
      // SAFETY: asArray/asObject establish the JSON container; AgentRunRecord is the route-owned row contract.
      return asArray(asObject(json)?.runs) as AgentRunRecord[];
    },
    refetchInterval: 20_000,
  });

  const runs = runsQuery.data ?? [];
  // SAFETY: the chart consumes the same agent-run rows returned by this page's query.
  const chartRuns = runs as RunGridRunInput[];
  const latestRun = runs[0];
  const routeState = createWorkspaceRouteState({
    kind: !companyId ? "needs_input" : runsQuery.error ? "degraded" : "ready",
    label: !companyId ? "Needs company" : runsQuery.error ? "Partial" : "Ready",
    detail: !companyId
      ? "Select a company before inspecting run envelopes."
      : runsQuery.error
        ? "Run index could not load. Existing direct run links may still work."
        : `${runs.length} recent run envelope${runs.length === 1 ? "" : "s"} available.`,
    primaryAction: latestRun
      ? latestRun.id && companySlug
        ? { label: "Open latest run", href: companyScopedRunHref(companySlug, latestRun.id) }
        : { label: "Open run list", href: "/workspace/runs" }
      : { label: "Start a task", href: "/workspace/issues" },
    requirements: [
      { label: "Company selected", met: !!companyId },
      { label: "Agent run API reachable", met: !runsQuery.error, detail: runsQuery.error ? "Check Company OS health." : undefined },
    ],
    evidence: [
      { label: "Run envelopes", available: runs.length > 0, detail: runs.length ? `${runs.length} loaded` : "No runs loaded yet." },
      { label: "Mutation firewall", available: true, detail: "Run detail pages keep proposed changes behind approval." },
    ],
    recovery: [
      { label: "Open tasks", href: "/workspace/issues", detail: "Create or resume a task to generate a run." },
      { label: "Check system health", href: "/workspace/runtime", detail: "Use this if the run index is degraded." },
    ],
  });

  return (
    <WorkspacePagePattern
      eyebrow="Evidence"
      title="Verified runs"
      description="Recent agent runs projected into the verified task envelope: status, missing evidence, final summary, and approval state."
      routeState={routeState}
    >
      <Card className="pc-panel border-admin-border">
        <CardHeader className="pb-3">
          <CardTitle className="text-base">Recent runs over time</CardTitle>
          <CardDescription>
            Each bar is one run scaled against a shared axis, so a slow run is visibly slow. Open runs are dashed
            because no duration has been measured yet.
          </CardDescription>
        </CardHeader>
        <CardContent>
          {!companyId ? (
            <p className="text-sm text-muted-foreground">Select a company to see the run grid.</p>
          ) : runsQuery.isLoading ? (
            <Skeleton className="h-40 w-full" />
          ) : runsQuery.error ? (
            <p className="text-sm text-muted-foreground">
              Run grid unavailable while the index is degraded.
            </p>
          ) : !companySlug ? (
            <p className="text-sm text-muted-foreground">Company scope is unavailable; run links are paused.</p>
          ) : (
            <>
              <RunGridChart runs={chartRuns} companySlug={companySlug} />
            </>
          )}
        </CardContent>
      </Card>

      <Card className="pc-panel border-admin-border">
        <CardHeader className="pb-3">
          <CardTitle className="text-base">Run envelopes</CardTitle>
          <CardDescription>Open a run to inspect the full evidence timeline and mutation firewall.</CardDescription>
        </CardHeader>
        <CardContent className="space-y-2">
          {!companyId ? (
            <p className="text-sm text-muted-foreground">Select a company to inspect verified runs.</p>
          ) : runsQuery.isLoading ? (
            Array.from({ length: 5 }).map((_, index) => <Skeleton key={index} className="h-16 w-full" />)
          ) : runsQuery.error ? (
            <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm">
              {runsQuery.error instanceof Error ? runsQuery.error.message : "Failed to load runs"}
            </div>
          ) : !companySlug ? (
            <p className="text-sm text-muted-foreground">Company scope is unavailable; run links are paused.</p>
          ) : runs.length === 0 ? (
            <p className="text-sm text-muted-foreground">No agent runs yet. Start a task from chat or an automation to create the first envelope.</p>
          ) : (
            runs.map((run) => {
              if (!run.id) return null;
              const verified = buildVerifiedTaskRun(run, []);
              return (
                <Link
                  key={run.id}
                  href={companyScopedRunHref(companySlug, run.id)}
                  className="grid gap-2 rounded border border-admin-border bg-black/10 p-3 transition-colors hover:bg-white/5 md:grid-cols-[140px_1fr_180px]"
                >
                  <div className="flex flex-wrap gap-2">
                    <Badge variant="outline" className="font-mono text-[10px]">
                      {verified.status}
                    </Badge>
                  </div>
                  <div className="min-w-0">
                    <p className="truncate text-sm font-medium text-foreground">{verified.finalSummary ?? verified.prompt ?? run.id}</p>
                    <p className="mt-1 font-mono text-[10px] text-muted-foreground">run {String(run.id).slice(0, 8)}</p>
                  </div>
                  <p className="text-[11px] text-muted-foreground">
                    {verified.missingEvidence.length === 0 ? "evidence complete" : `missing ${verified.missingEvidence.length}`}
                  </p>
                </Link>
              );
            })
          )}
        </CardContent>
      </Card>
    </WorkspacePagePattern>
  );
}
