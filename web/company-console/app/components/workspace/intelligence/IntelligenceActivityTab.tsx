"use client";

import { useQuery } from "@tanstack/react-query";

import { Badge } from "@/app/components/ui/badge";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { ScrollArea } from "@/app/components/ui/scroll-area";
import { Skeleton } from "@/app/components/ui/skeleton";
import { TabsContent } from "@/app/components/ui/tabs";
import type { HsmIntelligenceSummary, HsmSignalRow } from "@/app/lib/hsm-api-types";
import { isBooleanValue, isNumberValue, isRecordValue, isStringValue, type JsonValue } from "@/app/lib/json-value";
import { readKnownValue } from "@/app/lib/known-value";

function isSignal(value: JsonValue): value is HsmSignalRow {
  if (!isRecordValue(value)) return false;
  return isStringValue(value.id)
    && isStringValue(value.kind)
    && isStringValue(value.description)
    && isNumberValue(value.severity)
    && (value.composition_success === null || isBooleanValue(value.composition_success))
    && (value.escalated_to === null || isStringValue(value.escalated_to))
    && isStringValue(value.created_at);
}

function signalKindVariant(kind: string): "default" | "secondary" | "destructive" | "outline" {
  if (kind === "coherence_drop" || kind === "missing_capability") return "destructive";
  if (kind === "budget_overrun" || kind === "agent_anomaly" || kind === "capability_degraded" || kind === "composition_failed") return "outline";
  return "secondary";
}

function severityBar(severity: number): string {
  if (severity >= 0.8) return "bg-destructive";
  if (severity >= 0.6) return "bg-yellow-500";
  return "bg-muted-foreground/40";
}

function payloadPreview(payload: JsonValue | undefined, max = 120): string {
  try {
    const text = JSON.stringify(payload ?? {});
    return text.length <= max ? text : `${text.slice(0, max)}…`;
  } catch {
    return "…";
  }
}

function actionLabel(action: string): string {
  const labels = {
    task_created: "Task created",
    task_checkout_agent_profile: "Checkout",
    release_checkout: "Released",
    task_requires_human: "Requires human",
    task_spawn_subagents: "Spawned subagents",
    task_policy_decision: "Policy",
    task_run_terminal: "Run finished",
    task_capability_refs_updated: "Capabilities linked",
    paperclip_goals_synced: "Paperclip → Postgres goals",
    paperclip_dris_synced: "Paperclip → Postgres DRIs",
  } satisfies Record<string, string>;
  return readKnownValue(labels, action) ?? action;
}

function SignalFeed({ apiBase, companyId }: { apiBase: string; companyId: string }) {
  const query = useQuery({
    queryKey: ["hsm", "signals", apiBase, companyId],
    queryFn: async () => {
      const response = await fetch(`${apiBase}/api/company/companies/${companyId}/intelligence/signals?limit=60`);
      if (!response.ok) throw new Error(`${response.status}`);
      const raw: JsonValue = await response.json();
      const value = isRecordValue(raw) ? raw : {};
      return Array.isArray(value.signals) ? value.signals.filter(isSignal) : [];
    },
    refetchInterval: 30_000,
    enabled: Boolean(companyId),
  });
  const signals = query.data ?? [];
  return (
    <Card className="pc-panel border-admin-border">
      <CardHeader className="pb-2"><CardTitle className="text-base">Signals</CardTitle><CardDescription>Automated detections — capability issues, stale goals, budget anomalies, and more.</CardDescription></CardHeader>
      <CardContent className="p-0"><ScrollArea className="h-[min(48vh,420px)]"><div className="min-w-[380px] px-1">
        <div className="pc-table-header grid-cols-[6px_120px_1fr_70px]"><span /><span>Kind</span><span>Description</span><span>Severity</span></div>
        {query.isLoading ? Array.from({ length: 6 }).map((_, index) => <div key={index} className="flex gap-2 border-b border-admin-border px-3 py-3"><Skeleton className="h-4 w-24" /><Skeleton className="h-4 flex-1" /></div>)
          : query.error ? <p className="px-4 py-6 text-xs text-destructive">{query.error.message}</p>
            : signals.length === 0 ? <p className="px-4 py-6 text-sm text-muted-foreground">No signals yet. They appear once the Intelligence Layer runs a tick with Company OS data attached.</p>
              : signals.map((signal) => <div key={signal.id} className="pc-table-row grid grid-cols-[6px_120px_1fr_70px] gap-2 border-b border-admin-border">
                <span className={`mt-1.5 h-1.5 w-1.5 shrink-0 self-start rounded-full ${severityBar(signal.severity)}`} />
                <span><Badge variant={signalKindVariant(signal.kind)} className="text-[9px]">{signal.kind.replace(/_/g, " ")}</Badge><p className="mt-0.5 font-mono text-[9px] text-muted-foreground">{signal.created_at}</p></span>
                <span className="min-w-0"><p className="truncate text-[11px] text-foreground/90">{signal.description}</p>{signal.escalated_to ? <p className="font-mono text-[9px] text-muted-foreground">→ {signal.escalated_to}</p> : null}</span>
                <span className="flex items-center gap-1"><div className={`h-1.5 rounded-full ${severityBar(signal.severity)}`} style={{ width: `${Math.round(signal.severity * 48)}px` }} /><span className="font-mono text-[9px] text-muted-foreground">{(signal.severity * 100).toFixed(0)}%</span></span>
              </div>)}
      </div></ScrollArea></CardContent>
    </Card>
  );
}

export function IntelligenceActivityTab({ apiBase, companyId, intelligence, loading }: { apiBase: string; companyId: string; intelligence?: HsmIntelligenceSummary; loading: boolean }) {
  return (
    <TabsContent value="signals" className="space-y-4 pt-2">
      <SignalFeed apiBase={apiBase} companyId={companyId} />
      <Card className="pc-panel border-admin-border">
        <CardHeader className="pb-2"><CardTitle className="text-base">Activity feed</CardTitle><CardDescription>Recent task events — creation, assignments, escalations, and completions.</CardDescription></CardHeader>
        <CardContent className="p-0"><ScrollArea className="h-[min(48vh,420px)]"><div className="min-w-[360px] px-1">
          <div className="pc-table-header grid-cols-[120px_1fr_100px]"><span>When</span><span>Event</span><span>Subject</span></div>
          {loading ? Array.from({ length: 6 }).map((_, index) => <div key={index} className="flex gap-2 border-b border-admin-border px-3 py-3"><Skeleton className="h-4 w-24" /><Skeleton className="h-4 flex-1" /></div>)
            : !intelligence?.workflow_feed?.length ? <p className="px-4 py-6 text-sm text-muted-foreground">No workflow events yet for this company.</p>
              : intelligence.workflow_feed.map((event) => <div key={event.id} className="pc-table-row grid grid-cols-[120px_1fr_100px] gap-2 border-b border-admin-border">
                <span className="truncate font-mono text-[10px] text-muted-foreground">{event.created_at}</span>
                <span className="min-w-0"><Badge variant="outline" className="mr-1 text-[10px]">{actionLabel(event.action)}</Badge><span className="font-mono text-[10px] text-muted-foreground">{event.actor}</span><p className="mt-0.5 truncate font-mono text-[9px] text-muted-foreground/80">{payloadPreview(event.payload ?? {})}</p></span>
                <span className="truncate font-mono text-[10px] text-muted-foreground" title={event.subject_id}>{event.subject_type}:{event.subject_id.length > 10 ? `${event.subject_id.slice(0, 8)}…` : event.subject_id}</span>
              </div>)}
        </div></ScrollArea></CardContent>
      </Card>
    </TabsContent>
  );
}
