"use client";

import { useQuery } from "@tanstack/react-query";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { Skeleton } from "@/app/components/ui/skeleton";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { WorkspacePagePattern } from "@/app/components/workspace/WorkspacePagePattern";
import { VerifiedRunExplorer } from "@/app/components/workspace/VerifiedRunExplorer";
import { companyOsUrl } from "@/app/lib/company-api-url";
import { asArray, asObject, type AgentRunRecord } from "@/app/lib/runtime-contract";
import { createWorkspaceRouteState } from "@/app/lib/workspace-page-contract";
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
      {!companyId ? (
        <Card className="pc-panel border-admin-border">
          <CardContent className="py-5 text-sm text-muted-foreground">Select a company to inspect verified runs.</CardContent>
        </Card>
      ) : runsQuery.isLoading ? (
        <Card className="pc-panel border-admin-border">
          <CardHeader>
            <CardTitle className="text-base">Loading run receipts</CardTitle>
            <CardDescription>Reading the recent run index from Company OS.</CardDescription>
          </CardHeader>
          <CardContent className="space-y-2">
            <Skeleton className="h-32 w-full" />
            {Array.from({ length: 4 }).map((_, index) => <Skeleton key={index} className="h-12 w-full" />)}
          </CardContent>
        </Card>
      ) : runsQuery.error ? (
        <Card className="pc-panel border-destructive/40">
          <CardHeader>
            <CardTitle className="text-base">Run index unavailable</CardTitle>
            <CardDescription>
              {runsQuery.error instanceof Error ? runsQuery.error.message : "Company OS could not load recent runs."}
            </CardDescription>
          </CardHeader>
          <CardContent className="text-sm text-muted-foreground">Check Company OS health. Existing direct run links may still work.</CardContent>
        </Card>
      ) : !companySlug ? (
        <Card className="pc-panel border-admin-border">
          <CardContent className="py-5 text-sm text-muted-foreground">Company scope is unavailable; run links are paused.</CardContent>
        </Card>
      ) : (
        <VerifiedRunExplorer runs={runs} companySlug={companySlug} />
      )}
    </WorkspacePagePattern>
  );
}
