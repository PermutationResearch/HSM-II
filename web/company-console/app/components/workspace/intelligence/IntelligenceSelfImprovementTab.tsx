"use client";

import Link from "next/link";

import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { ScrollArea } from "@/app/components/ui/scroll-area";
import { Skeleton } from "@/app/components/ui/skeleton";
import { TabsContent } from "@/app/components/ui/tabs";
import type { HsmSelfImprovementProposal, HsmSelfImprovementSummary } from "@/app/lib/hsm-api-types";

type IntelligenceSelfImprovementTabProps = {
  summary?: HsmSelfImprovementSummary;
  proposals: HsmSelfImprovementProposal[];
  proposalsLoading: boolean;
  proposalsError: string | null;
  generating: boolean;
  nudging: boolean;
  replaying: boolean;
  applying: boolean;
  confirmingApply: string | null;
  onGenerate: () => void;
  onNudge: () => void;
  onReplay: (id: string) => void;
  onRequestApply: (id: string | null) => void;
  onApply: (id: string) => void;
};

export function IntelligenceSelfImprovementTab({
  summary,
  proposals,
  proposalsLoading,
  proposalsError,
  generating,
  nudging,
  replaying,
  applying,
  confirmingApply,
  onGenerate,
  onNudge,
  onReplay,
  onRequestApply,
  onApply,
}: IntelligenceSelfImprovementTabProps) {
  const metrics = [
    { value: summary?.total_failures_7d ?? 0, label: "Failures (7d)" },
    { value: `${Math.round((summary?.first_pass_success_rate_7d ?? 1) * 100)}%`, label: "First-pass success" },
    { value: `${Math.round((summary?.repeat_failure_rate_7d ?? 0) * 100)}%`, label: "Repeat failure rate" },
    { value: summary?.proposals_created_7d ?? 0, label: "Proposals (7d)" },
    { value: summary?.proposals_applied_7d ?? 0, label: "Applied (7d)" },
    { value: `${Math.round((summary?.rollback_rate_7d ?? 0) * 100)}%`, label: "Rollback rate" },
  ];
  return (
    <TabsContent value="self-improvement" className="space-y-4 pt-2">
      <Card className="pc-panel border-admin-border">
        <CardHeader className="pb-2">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div><CardTitle className="text-base">Self-improvement</CardTitle><CardDescription>Failure-driven improvement proposals: generate, replay, and apply after review.</CardDescription></div>
            <div className="flex gap-2">
              <Button size="sm" variant="outline" className="h-7 border-admin-border text-[11px]" disabled={generating} onClick={onGenerate}>{generating ? "Generating…" : "Generate proposals"}</Button>
              <Button size="sm" variant="outline" className="h-7 border-admin-border text-[11px]" disabled={nudging} onClick={onNudge}>{nudging ? "Running…" : "Run weekly nudge"}</Button>
            </div>
          </div>
        </CardHeader>
        <CardContent className="grid grid-cols-2 gap-3 pt-0 sm:grid-cols-3 lg:grid-cols-6">
          {metrics.map((metric) => <div key={metric.label} className="rounded border border-admin-border px-3 py-2"><p className="font-mono text-lg">{metric.value}</p><p className="text-[11px] text-muted-foreground">{metric.label}</p></div>)}
        </CardContent>
      </Card>

      <Card className="pc-panel border-admin-border">
        <CardHeader className="pb-2"><CardTitle className="text-base">Portability</CardTitle><CardDescription>Import, export, and migrate skills across systems.</CardDescription></CardHeader>
        <CardContent className="grid gap-2 text-[11px] text-muted-foreground sm:grid-cols-2">
          <p>Skills can be exported and imported between systems without losing their history.</p>
          <p>Safely migrate skills, memory, and settings from older setups with a preview-first approach.</p>
          <p>See which backend options support low-cost idle operation.</p>
          <p>Full Hermes skill import is available in the Marketplace.</p>
          <div className="sm:col-span-2"><Link href="/workspace/marketplace" className="inline-flex items-center gap-1 text-[11px] text-primary underline-offset-2 hover:underline">Open marketplace actions</Link></div>
        </CardContent>
      </Card>

      <Card className="pc-panel border-admin-border">
        <CardHeader className="pb-2"><CardTitle className="text-base">Proposals</CardTitle><CardDescription>Suggested fixes generated from past failures. Replay to test, then apply.</CardDescription></CardHeader>
        <CardContent className="p-0">
          <ScrollArea className="h-[min(46vh,420px)]"><div className="min-w-[760px]">
            <div className="pc-table-header grid-cols-[180px_100px_110px_100px_120px_120px]"><span>Created</span><span>Status</span><span>Patch</span><span>Target</span><span>Replay</span><span>Apply</span></div>
            {proposalsLoading ? Array.from({ length: 5 }).map((_, index) => <div key={index} className="flex gap-2 border-b border-admin-border px-3 py-3"><Skeleton className="h-4 w-28" /><Skeleton className="h-4 w-20" /><Skeleton className="h-4 flex-1" /></div>)
              : proposalsError ? <p className="px-4 py-4 text-xs text-destructive">{proposalsError}</p>
                : proposals.length === 0 ? <div className="px-4 py-6"><p className="text-sm text-muted-foreground">No proposals yet.</p><p className="mt-1 text-[11px] text-muted-foreground/70">Generate proposals above, or wait for the weekly nudge to surface patterns automatically.</p></div>
                  : proposals.map((proposal) => {
                    const canReplay = proposal.status === "proposed" || proposal.status === "replay_failed";
                    const canApply = proposal.status === "replay_passed";
                    return <div key={proposal.id} className="pc-table-row grid grid-cols-[180px_100px_110px_100px_120px_120px] gap-2 border-b border-admin-border">
                      <span className="truncate font-mono text-[10px] text-muted-foreground" title={proposal.created_at}>{proposal.created_at}</span>
                      <span><Badge variant={proposal.status === "applied" ? "default" : proposal.status === "replay_failed" ? "destructive" : "outline"} className="text-[9px]">{proposal.status.replace(/_/g, " ")}</Badge></span>
                      <span className="truncate text-[11px] text-foreground/90" title={proposal.patch_kind}>{proposal.patch_kind}</span>
                      <span className="truncate font-mono text-[10px] text-muted-foreground" title={proposal.target_surface}>{proposal.target_surface}</span>
                      <span><Button size="sm" variant="outline" className="h-7 border-admin-border text-[10px]" disabled={!canReplay || replaying} onClick={() => onReplay(proposal.id)}>{replaying ? "…" : "Replay"}</Button></span>
                      <span>{confirmingApply === proposal.id ? <span className="flex gap-1"><Button size="sm" variant="destructive" className="h-7 text-[10px]" disabled={applying} onClick={() => onApply(proposal.id)}>Confirm</Button><Button size="sm" variant="ghost" className="h-7 text-[10px]" onClick={() => onRequestApply(null)}>Cancel</Button></span> : <Button size="sm" variant="outline" className="h-7 border-admin-border text-[10px]" disabled={!canApply || applying} onClick={() => onRequestApply(proposal.id)}>{applying ? "…" : "Apply"}</Button>}</span>
                    </div>;
                  })}
          </div></ScrollArea>
        </CardContent>
      </Card>
    </TabsContent>
  );
}
