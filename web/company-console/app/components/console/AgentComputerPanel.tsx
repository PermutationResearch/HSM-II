"use client";

import { useQuery } from "@tanstack/react-query";
import { AlertTriangle, CheckCircle2, Computer, Loader2 } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";

type BrowserCapabilityProfile = {
  ephemeral?: boolean;
  long_lived_authenticated_state?: boolean;
  video?: boolean;
  webgl?: boolean;
  bot_challenge_tls?: boolean;
  provider?: "browserbase" | "cloudflare_kitesurf";
};

type ComputerLease = {
  lease_id: string;
  task_id: string;
  run_id: string;
  dispatch_generation: string;
  state: string;
  workspace_provider: string | null;
  workspace_attached: boolean;
  terminal_provider: string | null;
  terminal_attached: boolean;
  browser_provider: string | null;
  browser_attached: boolean;
  browser_capability_profile: BrowserCapabilityProfile | null;
  tool_allowlist_digest: string;
  granted_tools: string[];
  created_at: string;
  updated_at: string;
  heartbeat_at: string;
  terminal_reason: string | null;
};

function timestamp(value: string): string {
  const parsed = Date.parse(value);
  return Number.isFinite(parsed) ? new Date(parsed).toLocaleString() : "—";
}

function Resource({ label, provider, attached }: { label: string; provider: string | null; attached: boolean }) {
  return (
    <div className="rounded-md border border-admin-border bg-muted/20 p-3">
      <p className="text-xs text-muted-foreground">{label}</p>
      <p className="mt-1 text-sm font-medium text-foreground">{provider ?? "Not provisioned"}</p>
      <Badge variant={attached ? "secondary" : "outline"} className="mt-2 text-[10px]">
        {attached ? "attached" : "not attached"}
      </Badge>
    </div>
  );
}

export function AgentComputerPanel({
  apiBase,
  companyId,
  agentId,
}: {
  apiBase: string;
  companyId: string;
  agentId: string;
}) {
  const { data, isLoading, error } = useQuery({
    queryKey: ["hsm", "agent-computer-leases", apiBase, companyId, agentId],
    queryFn: async () => {
      const response = await fetch(
        `${apiBase}/api/company/companies/${companyId}/agents/${agentId}/computer-leases`,
        { cache: "no-store" },
      );
      if (!response.ok) throw new Error(`Lease status unavailable (${response.status})`);
      // SAFETY: the authenticated Company OS computer-leases route returns this bounded, secret-free projection.
      return response.json() as Promise<{ leases: ComputerLease[] }>;
    },
    refetchInterval: 10_000,
  });

  return (
    <Card className="border-admin-border">
      <CardHeader>
        <CardTitle className="flex items-center gap-2 text-base">
          <Computer className="size-4" aria-hidden />
          Computer leases
        </CardTitle>
        <CardDescription>
          Per-run workspace, terminal, browser, admitted Executor tools, and cleanup state. Provider handles are never shown.
        </CardDescription>
      </CardHeader>
      <CardContent className="space-y-4">
        {isLoading ? (
          <p className="flex items-center gap-2 text-sm text-muted-foreground"><Loader2 className="size-4 animate-spin" /> Loading lease status…</p>
        ) : error ? (
          <p role="alert" className="flex items-center gap-2 text-sm text-destructive"><AlertTriangle className="size-4" /> {error.message}</p>
        ) : data?.leases.length ? data.leases.map((lease) => {
          const cleanupPending = lease.state === "cleanup_pending";
          const failed = lease.state === "failed";
          return (
            <section key={lease.lease_id} className="space-y-3 rounded-lg border border-admin-border p-4">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div>
                  <p className="text-sm font-semibold text-foreground">Run lease <code className="font-mono text-xs">{lease.lease_id}</code></p>
                  <p className="mt-1 text-xs text-muted-foreground">Updated {timestamp(lease.updated_at)} · heartbeat {timestamp(lease.heartbeat_at)}</p>
                </div>
                <Badge variant={cleanupPending || failed ? "destructive" : lease.state === "active" ? "secondary" : "outline"}>
                  {lease.state}
                </Badge>
              </div>

              {cleanupPending || failed ? (
                <p className="flex items-start gap-2 rounded-md bg-destructive/10 p-3 text-sm text-destructive">
                  <AlertTriangle className="mt-0.5 size-4 shrink-0" />
                  {cleanupPending ? "Cleanup needs reconciliation" : "Provisioning failed"}
                  {lease.terminal_reason ? `: ${lease.terminal_reason}` : "."}
                </p>
              ) : lease.state === "released" ? (
                <p className="flex items-center gap-2 text-sm text-muted-foreground"><CheckCircle2 className="size-4" /> Resources released.</p>
              ) : null}

              <div className="grid gap-2 sm:grid-cols-3">
                <Resource label="Workspace" provider={lease.workspace_provider} attached={lease.workspace_attached} />
                <Resource label="Terminal" provider={lease.terminal_provider} attached={lease.terminal_attached} />
                <Resource label="Browser" provider={lease.browser_provider} attached={lease.browser_attached} />
              </div>

              {lease.browser_capability_profile ? (
                <div className="rounded-md border border-admin-border bg-muted/20 p-3 text-xs">
                  <p className="font-medium text-foreground">Browser capability profile</p>
                  <pre className="mt-2 overflow-x-auto whitespace-pre-wrap font-mono text-muted-foreground">
                    {JSON.stringify(lease.browser_capability_profile, null, 2)}
                  </pre>
                </div>
              ) : null}

              <div>
                <p className="text-xs font-medium text-foreground">Granted Executor tools ({lease.granted_tools.length})</p>
                {lease.granted_tools.length ? (
                  <div className="mt-2 flex flex-wrap gap-1.5">
                    {lease.granted_tools.map((tool) => <Badge key={tool} variant="outline" className="font-mono text-[10px]">{tool}</Badge>)}
                  </div>
                ) : <p className="mt-1 text-xs text-muted-foreground">No tools granted on this lease.</p>}
              </div>
              <p className="font-mono text-[10px] text-muted-foreground">Task {lease.task_id} · Run {lease.run_id} · Generation {lease.dispatch_generation}</p>
            </section>
          );
        }) : (
          <p className="text-sm text-muted-foreground">No computer lease has been acquired for this bot.</p>
        )}
      </CardContent>
    </Card>
  );
}
