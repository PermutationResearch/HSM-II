"use client";

import Link from "next/link";
import { useQuery } from "@tanstack/react-query";
import { RefreshCw, Shield } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import {
  fetchMacWorkspaceSecurity,
  macSecurityQueryKey,
  type MacWorkspaceSecuritySnapshot,
} from "@/app/lib/macos-workspace-security";

type ViewProps = {
  snapshot?: MacWorkspaceSecuritySnapshot;
  companySelected: boolean;
  companySlug: string | null;
  loading: boolean;
  refreshing: boolean;
  error: string | null;
  onRefresh: () => void;
};

const EVENT_LABELS = {
  workspace_baseline_admitted: "Fixed diagnostic admitted",
  workspace_baseline_tool_start: "Fixed diagnostic started",
  workspace_baseline_tool_complete: "Fixed diagnostic completed",
  workspace_baseline_terminal: "Fixed diagnostic settled",
};

export function MacWorkspaceSecurityView({
  snapshot,
  companySelected,
  companySlug,
  loading,
  refreshing,
  error,
  onRefresh,
}: ViewProps) {
  return (
    <section
      aria-labelledby="mac-workspace-security-title"
      aria-busy={loading || refreshing}
      className="rounded-lg border border-border bg-card p-4 sm:p-5"
    >
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div>
          <h2
            id="mac-workspace-security-title"
            className="flex items-center gap-2 text-sm font-semibold"
          >
            <Shield className="size-4 text-muted-foreground" aria-hidden="true" />
            Mac workspace security
          </h2>
          <p className="mt-1 max-w-3xl text-xs leading-5 text-muted-foreground">
            Review saved policy and server diagnostic receipts. Host enforcement requires its own
            authenticated evidence.
          </p>
        </div>
        <Button
          variant="outline"
          size="sm"
          disabled={!companySelected || loading || refreshing}
          onClick={onRefresh}
        >
          <RefreshCw className="size-3.5" aria-hidden="true" />
          {refreshing ? "Refreshing…" : "Refresh status"}
        </Button>
      </div>
      {!companySelected ? (
        <p className="mt-4 text-sm text-muted-foreground">
          Select a company to inspect Mac security status.
        </p>
      ) : loading ? (
        <p className="mt-4 text-sm text-muted-foreground" role="status">
          Loading Mac security status…
        </p>
      ) : error ? (
        <p className="mt-4 text-sm text-destructive" role="alert">
          {error}
        </p>
      ) : snapshot ? (
        <div className="mt-5 space-y-5">
          <div className="flex flex-wrap items-center gap-2" role="status">
            <Badge variant="outline">Runtime integration blocked</Badge>
            <Badge variant="secondary">Package 0 gate: {snapshot.gate.state}</Badge>
          </div>
          {snapshot.gate.evidenceRef ? (
            <p className="break-all text-xs text-muted-foreground">
              Gate evidence reference: {snapshot.gate.evidenceRef}
            </p>
          ) : null}
          <div className="grid gap-5 md:grid-cols-2">
            <section aria-labelledby="mac-policy-sync-title" className="min-w-0">
              <h3 id="mac-policy-sync-title" className="text-sm font-medium">
                Policy sync
              </h3>
              <p className="mt-2 text-xs leading-5">
                Not connected. No authenticated host acknowledgement is available.
              </p>
              <p className="mt-1 text-xs leading-5 text-muted-foreground">
                A saved policy records intent; it does not show that a Mac applied it.
              </p>
            </section>
            <section aria-labelledby="mac-telemetry-title">
              <h3 id="mac-telemetry-title" className="text-sm font-medium">
                Security telemetry
              </h3>
              <p className="mt-2 text-xs leading-5">
                {snapshot.telemetry.status === "server_receipts_only"
                  ? "Server diagnostic receipts only. Host security telemetry is not connected."
                  : "Not connected. No host security telemetry is available."}
              </p>
              <p className="mt-1 text-xs leading-5 text-muted-foreground">
                Process, file, network, and proxy activity are not measured here.
              </p>
            </section>
          </div>
          <section
            aria-labelledby="mac-desired-policy-title"
            className="border-t border-border pt-4"
          >
            <h3 id="mac-desired-policy-title" className="text-sm font-medium">
              Desired policies
            </h3>
            {snapshot.desiredPolicies.length === 0 ? (
              <p className="mt-2 text-xs text-muted-foreground">
                No desired Mac security policy has been saved.
              </p>
            ) : (
              <ul className="mt-3 space-y-3">
                {snapshot.desiredPolicies.map((policy) => (
                  <li
                    key={policy.policyId}
                    className="min-w-0 rounded border border-border p-3 text-xs"
                  >
                    <p className="break-all font-medium">Workspace {policy.workspaceId}</p>
                    <dl className="mt-2 grid gap-2 text-muted-foreground">
                      <div>
                        <dt>Host</dt>
                        <dd className="break-all font-mono">{policy.hostId}</dd>
                      </div>
                      <div>
                        <dt>Revision</dt>
                        <dd className="break-all font-mono">{policy.revisionId}</dd>
                      </div>
                      <div>
                        <dt>Policy digest</dt>
                        <dd className="break-all font-mono">{policy.policyDigest}</dd>
                      </div>
                      <div>
                        <dt>Profile digest</dt>
                        <dd className="break-all font-mono">
                          {policy.profileDigest ?? "Not recorded"}
                        </dd>
                      </div>
                      <div>
                        <dt>Proxy digest</dt>
                        <dd className="break-all font-mono">
                          {policy.proxyDigest ?? "Not recorded"}
                        </dd>
                      </div>
                      <div>
                        <dt>Allowed HTTPS destinations (port 443)</dt>
                        <dd className="break-words">{policy.allowedHttpsHosts.join(", ")}</dd>
                      </div>
                      <div>
                        <dt>Saved</dt>
                        <dd>
                          <time dateTime={policy.createdAt}>{policy.createdAt}</time>
                        </dd>
                      </div>
                    </dl>
                  </li>
                ))}
              </ul>
            )}
          </section>
          <section
            aria-labelledby="mac-security-events-title"
            className="border-t border-border pt-4"
          >
            <h3 id="mac-security-events-title" className="text-sm font-medium">
              Recorded server receipts
            </h3>
            {snapshot.telemetry.events.length === 0 ? (
              <p className="mt-2 text-xs text-muted-foreground">
                No server diagnostic receipts in this view. This does not establish that no security
                events occurred.
              </p>
            ) : (
              <ol className="mt-3 divide-y divide-border">
                {snapshot.telemetry.events.map((event) => (
                  <li key={event.eventId} className="min-w-0 py-3 text-xs">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <span className="font-medium">{EVENT_LABELS[event.kind]}</span>
                      <Badge
                        variant={
                          event.decision === "error" || event.decision === "denied"
                            ? "destructive"
                            : "outline"
                        }
                      >
                        {event.decision}
                      </Badge>
                    </div>
                    <p className="mt-1 text-muted-foreground">
                      <time dateTime={event.observedAt}>{event.observedAt}</time> · Server
                      diagnostic
                    </p>
                    {event.reasonCode ? (
                      <p className="mt-1 break-words">Reason: {event.reasonCode}</p>
                    ) : null}
                    <p className="mt-1 break-all font-mono text-muted-foreground">
                      Receipt {event.eventId}
                    </p>
                    <p className="mt-1 break-all font-mono text-muted-foreground">
                      Task {event.taskId}
                    </p>
                    {event.runId && companySlug ? (
                      <Link
                        className="mt-2 inline-block underline underline-offset-4"
                        href={`/workspace/companies/${encodeURIComponent(companySlug)}/runs/${encodeURIComponent(event.runId)}`}
                      >
                        Inspect recorded run
                      </Link>
                    ) : null}
                  </li>
                ))}
              </ol>
            )}
            {snapshot.completeness.truncated ? (
              <p className="mt-3 text-xs text-muted-foreground" role="note">
                Showing {snapshot.completeness.returned} receipts; older records are outside this
                bounded view.
              </p>
            ) : null}
          </section>
        </div>
      ) : null}
    </section>
  );
}

export function MacWorkspaceSecurityPanel() {
  const { companyId, companies } = useWorkspace();
  const companySlug = companies.find((company) => company.id === companyId)?.slug ?? null;
  const query = useQuery({
    queryKey: macSecurityQueryKey(companyId),
    enabled: Boolean(companyId),
    queryFn: ({ signal }) => {
      if (!companyId) throw new Error("Select a company to inspect Mac security status.");
      return fetchMacWorkspaceSecurity(companyId, signal);
    },
  });
  return (
    <MacWorkspaceSecurityView
      snapshot={query.data}
      companySelected={Boolean(companyId)}
      companySlug={companySlug}
      loading={Boolean(companyId) && query.isPending}
      refreshing={query.isFetching && !query.isPending}
      error={
        query.error
          ? "Mac security status is unavailable. Refresh to retry the recorded status."
          : null
      }
      onRefresh={() => {
        void query.refetch();
      }}
    />
  );
}
