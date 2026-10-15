"use client";

import { useState } from "react";
import { trustPresentation } from "@/app/lib/run-story-trust";
import { useQuery } from "@tanstack/react-query";
import { Badge } from "@/app/components/ui/badge";
import { Skeleton } from "@/app/components/ui/skeleton";
import { RunStoryActionBar } from "@/app/components/console/RunStoryActionBar";
import { RunStoryDecisionCards } from "@/app/components/console/RunStoryDecisionCards";
import { RunStoryEvidenceRail } from "@/app/components/console/RunStoryEvidenceRail";
import { RunStoryInspector } from "@/app/components/console/RunStoryInspector";
import { RunStoryNodeTree } from "@/app/components/console/RunStoryNodeTree";
import { RunStoryOperatorVocabulary } from "@/app/components/console/RunStoryOperatorVocabulary";
import { RunStoryRawEvidence } from "@/app/components/console/RunStoryRawEvidence";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { evidenceLabel, fetchOperatorVocabulary, fetchRunStory, frameForSelection, partialStoryWindows, resolveStoryEvidence, type RunStory, type RunStoryEvidenceRef, type RunTrustAxis, type RunTrustVerdict } from "@/app/lib/run-story";

function statusVariant(outcome: string): "default" | "secondary" | "destructive" | "outline" {
  // Lifecycle success is deliberately neutral. Only the two independent trust
  // axes below may display a positive trust verdict.
  if (outcome === "succeeded") return "secondary";
  if (outcome === "failed" || outcome === "cancelled") return "destructive";
  if (outcome === "operator_handoff") return "outline";
  return "secondary";
}

function trustVariant(state: RunTrustAxis["state"]): "default" | "secondary" | "destructive" | "outline" {
  if (state === "pass") return "default";
  if (state === "fail") return "destructive";
  return "outline";
}

function TrustAxisCard({ title, axis }: { title: string; axis: RunTrustAxis }) {
  return (
    <article className="rounded border border-admin-border/70 bg-black/10 p-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h3 className="text-[10px] font-medium uppercase tracking-[0.14em] text-muted-foreground">{title}</h3>
        <Badge variant={trustVariant(axis.state)} className="font-mono text-[9px]">{axis.state.replaceAll("_", " ")}</Badge>
      </div>
      <p className="mt-2 text-xs leading-5 text-foreground">{axis.label}</p>
      <p className="mt-1 font-mono text-[9px] text-muted-foreground">{axis.reason_codes.join(" · ")}</p>
      <p className="mt-1 text-[10px] text-muted-foreground">{axis.evidence_refs.length} evidence reference{axis.evidence_refs.length === 1 ? "" : "s"}</p>
    </article>
  );
}

function EvidenceDetails({ story, refs }: { story: RunStory; refs: RunStoryEvidenceRef[] }) {
  if (refs.length === 0) return <p className="text-[10px] text-muted-foreground">No individual evidence reference is available.</p>;
  return <ul className="space-y-2">{refs.map((ref) => {
    const evidence = resolveStoryEvidence(story, ref);
    return <li key={`${ref.kind}-${ref.id}-${ref.event_seq ?? ""}`} className="min-w-0">
      <details className="rounded border border-admin-border/60 p-2">
        <summary className="cursor-pointer break-all font-mono text-[10px] text-foreground">{evidenceLabel(ref)}</summary>
        {evidence ? <pre className="mt-2 max-h-64 overflow-auto whitespace-pre-wrap break-all font-mono text-[9px] text-muted-foreground">{JSON.stringify(evidence, null, 2)}</pre>
          : <p className="mt-2 text-[10px] text-amber-100">Source is outside this bounded story view.</p>}
      </details>
    </li>;
  })}</ul>;
}

export function TrustVerdictPanel({ verdict }: { verdict: RunTrustVerdict }) {
  const trust = trustPresentation(verdict);
  return (
        <section className="mt-4" aria-labelledby="run-trust-verdict-title" data-testid="run-trust-verdict">
          <div className="mb-2 flex flex-wrap items-end justify-between gap-2">
            <div>
              <h2 id="run-trust-verdict-title" className="text-sm font-medium text-foreground">Two-part trust verdict</h2>
              <p className="mt-1 text-xs text-muted-foreground">A truthful settlement and a good result are different claims.</p>
            </div>
            <p className="max-w-xl text-xs text-muted-foreground">{trust.recommendation}</p>
          </div>
          <div className="grid gap-2 md:grid-cols-2">
            <TrustAxisCard title="Execution integrity" axis={trust.executionIntegrity} />
            <TrustAxisCard title="Outcome quality" axis={trust.outcomeQuality} />
          </div>
        </section>
  );
}

export function VerifiedRunTimeline({ runId, companyId }: { runId: string; companyId: string }) {
  const { apiBase } = useWorkspace();
  const [selectedFrameId, setSelectedFrameId] = useState<string | null>(null);
  const queryKey = ["hsm", "run-story-v1", apiBase, companyId, runId];
  const storyQuery = useQuery({
    queryKey,
    enabled: Boolean(companyId && runId),
    queryFn: () => fetchRunStory(apiBase, companyId!, runId),
    refetchInterval: 10_000,
  });
  const vocabularyQuery = useQuery({
    queryKey: ["hsm", "operator-vocabulary-v1", apiBase],
    enabled: Boolean(companyId),
    queryFn: () => fetchOperatorVocabulary(apiBase),
    staleTime: 60_000,
  });

  if (!companyId) return <p className="pc-page-desc">Select a company to inspect a run story.</p>;
  if (storyQuery.isLoading) {
    return <div className="space-y-3"><Skeleton className="h-28 w-full" /><Skeleton className="h-72 w-full" /></div>;
  }
  if (storyQuery.error || !storyQuery.data) {
    return <div role="alert" className="rounded border border-destructive/40 bg-destructive/10 p-4 text-sm">{storyQuery.error instanceof Error ? storyQuery.error.message : "Run story not found"}</div>;
  }

  const story = storyQuery.data;
  const frame = frameForSelection(story, selectedFrameId);
  const effectiveFrameId = frame?.id ?? null;
  const usage = story.economics.usage;
  const partialWindows = partialStoryWindows(story.projection.completeness ?? story.projection.windows);

  return (
    <div className="space-y-4" data-testid="verified-run-timeline" aria-busy={storyQuery.isFetching}>
      <header className="border-y border-admin-border py-4">
        <div className="flex flex-wrap items-center gap-2">
          <Badge variant={statusVariant(story.run.outcome)} className="font-mono text-[10px]">{story.run.status}</Badge>
          <Badge variant="outline" className="font-mono text-[10px]">run {story.run.id.slice(0, 8)}</Badge>
          <Badge variant={story.projection.degraded ? "outline" : "secondary"} className="font-mono text-[10px]">{story.projection.mode}</Badge>
          {story.run.result_withheld ? <Badge variant="outline" className="font-mono text-[10px]">result withheld</Badge> : null}
        </div>
        <div className="mt-3 grid gap-3 md:grid-cols-[1fr_auto] md:items-end">
          <div>
            <h2 className="text-lg font-medium text-foreground">{String(story.run.task.title ?? "Run story")}</h2>
            <p className="mt-1 max-w-3xl text-sm leading-6 text-muted-foreground">{story.run.summary ?? story.run.current_blocker?.label ?? "No settled result summary is available."}</p>
          </div>
          <dl className="grid grid-cols-2 gap-x-5 gap-y-1 font-mono text-[10px]">
            <div><dt className="text-muted-foreground">Next</dt><dd className="text-foreground">{story.run.next_action.label}</dd></div>
            <div><dt className="text-muted-foreground">Tokens</dt><dd className="text-foreground">{usage.known ? String(usage.total_tokens ?? "unknown") : "unknown"}</dd></div>
            <div><dt className="text-muted-foreground">Cost</dt><dd className="text-foreground">{usage.known && usage.cost_usd != null ? `$${usage.cost_usd}` : "unknown"}</dd></div>
            <div><dt className="text-muted-foreground">Terminal</dt><dd className="text-foreground">{story.run.terminal ? "yes" : "no"}</dd></div>
          </dl>
        </div>
        <TrustVerdictPanel verdict={story.trust} />
        {story.projection.degraded ? <p role="note" className="mt-3 border-l-2 border-amber-300/60 pl-3 text-xs text-amber-100">Degraded projection: {story.projection.reasons.join(", ")}</p> : null}
        {partialWindows.length > 0 ? <div role="note" className="mt-3 border-l-2 border-amber-300/60 pl-3 text-xs text-amber-100" data-testid="run-story-partial">
          <p>This story is a bounded view. Some evidence is outside the returned page:</p>
          <ul className="mt-1 flex flex-wrap gap-x-3 gap-y-1 font-mono text-[10px]">
            {partialWindows.map((window) => <li key={window.section}>{window.section.replaceAll("_", " ")} {window.returned}/{window.total}</li>)}
          </ul>
        </div> : null}
      </header>

      <section aria-labelledby="run-story-claim-checks-title" className="border-t border-admin-border pt-3" data-testid="run-story-claim-checks">
        <h2 id="run-story-claim-checks-title" className="text-sm font-medium text-foreground">Claim checks</h2>
        <p className="mt-1 text-xs text-muted-foreground">These checks cover fixed ledger propositions. Summary wording is not independently verified.</p>
        <ul className="mt-3 grid gap-2 md:grid-cols-2">
          {(story.claim_checks ?? []).map((claim) => <li key={claim.code} className="rounded border border-admin-border/70 bg-black/10 p-3">
            <div className="flex flex-wrap items-start justify-between gap-2">
              <p className="max-w-md text-xs text-foreground">{claim.statement}</p>
              <Badge variant={claim.status === "contradicted" ? "destructive" : claim.status === "supported" ? "default" : "outline"} className="font-mono text-[9px]">{claim.status}</Badge>
            </div>
            <p className="mt-1 font-mono text-[9px] text-muted-foreground">{claim.reason_code.replaceAll("_", " ")}</p>
            <div className="mt-2"><EvidenceDetails story={story} refs={claim.evidence_refs} /></div>
          </li>)}
        </ul>
      </section>

      <RunStoryOperatorVocabulary
        vocabulary={vocabularyQuery.data ?? null}
        loading={vocabularyQuery.isLoading}
        error={vocabularyQuery.error}
      />

      <RunStoryDecisionCards decisions={story.decisions} window={story.projection.windows.decisions} />

      <div className="grid gap-4 xl:grid-cols-[15rem_minmax(0,1fr)_19rem]">
        <div className="border-b border-admin-border pb-4 xl:border-b-0 xl:border-r xl:pb-0 xl:pr-4"><RunStoryNodeTree nodes={story.node_tree} selectedFrameId={effectiveFrameId} onSelect={setSelectedFrameId} /></div>
        <div className="min-w-0 border-b border-admin-border pb-4 xl:border-b-0 xl:border-r xl:pb-0 xl:pr-4"><RunStoryEvidenceRail events={story.events} window={story.projection.windows.events} selectedFrameId={effectiveFrameId} onSelectFrame={setSelectedFrameId} /></div>
        <RunStoryInspector apiBase={apiBase} companyId={companyId} story={story} frame={frame} />
      </div>

      <section aria-labelledby="run-story-conclusions-title" className="border-t border-admin-border pt-3">
        <h2 id="run-story-conclusions-title" className="mb-2 text-sm font-medium text-foreground">Ledger conclusions</h2>
        <ul className="grid gap-2 md:grid-cols-2">
          {story.conclusions.map((conclusion) => <li key={conclusion.code} className="border-l-2 border-foreground/30 pl-3 text-xs text-muted-foreground"><span className="text-foreground">{conclusion.label}</span><span className="ml-2 font-mono text-[9px]">{conclusion.state}</span><div className="mt-2"><EvidenceDetails story={story} refs={conclusion.evidence_refs} /></div></li>)}
        </ul>
      </section>

      <RunStoryActionBar apiBase={apiBase} actions={story.legal_actions} onChanged={() => void storyQuery.refetch()} />
      <RunStoryRawEvidence story={story} />
    </div>
  );
}
