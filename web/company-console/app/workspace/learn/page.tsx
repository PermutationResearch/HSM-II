"use client";

import { useMemo, useState } from "react";
import { ChevronDown, ChevronUp, Loader2, MessageCircleMore, ShieldCheck } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { useCompanyDecisionStories } from "@/app/lib/decision-episode-queries";
import {
  buildRecurringOverridePatterns,
  outcomeEvidenceLabel,
  type RecurringOverridePattern,
} from "@/app/components/workspace/recurring-overrides-model";

function dateLabel(value: string): string {
  const date = new Date(value);
  if (Number.isNaN(date.valueOf())) return "Date unavailable";
  return date.toLocaleDateString(undefined, { month: "short", day: "numeric", year: "numeric" });
}

function PatternDetails({ pattern }: { pattern: RecurringOverridePattern }) {
  return (
    <ol className="mt-4 space-y-3 border-t border-admin-border/70 pt-4" aria-label="Decision evidence">
      {pattern.occurrences.map((occurrence, index) => (
        <li key={occurrence.episodeId} className="border-l border-admin-border pl-3">
          <p className="font-mono text-[10px] uppercase tracking-[0.08em] text-muted-foreground">
            Decision {index + 1} · {dateLabel(occurrence.openedAt)}
          </p>
          <p className="mt-1 text-sm text-foreground">{occurrence.question}</p>
          <p className="mt-1 text-xs text-muted-foreground">
            Company OS suggested <span className="text-foreground">{occurrence.recommendedOption}</span>; a person chose{" "}
            <span className="text-foreground">{occurrence.selectedOption}</span>.
          </p>
          <p className="mt-1 text-xs text-muted-foreground">Reason recorded: {occurrence.reason}</p>
          <p className="mt-1 text-xs text-muted-foreground">
            {occurrence.hasMatureOutcomeEvidence ? "Mature outcome evidence is attached." : "Outcome evidence is still pending."}
          </p>
        </li>
      ))}
    </ol>
  );
}

function PatternRow({ pattern, index }: { pattern: RecurringOverridePattern; index: number }) {
  const [expanded, setExpanded] = useState(false);
  const count = pattern.occurrences.length;
  const detailId = `recurring-override-${index}`;
  const firstReason = pattern.occurrences[0]?.reason;

  return (
    <article className="px-4 py-5 sm:px-5">
      <div className="flex gap-3">
        <div className="mt-0.5 flex size-7 shrink-0 items-center justify-center rounded-full border border-primary/30 bg-primary/10 text-primary">
          <MessageCircleMore className="size-3.5" aria-hidden="true" />
        </div>
        <div className="min-w-0 flex-1">
          <p className="font-mono text-[10px] uppercase tracking-[0.1em] text-muted-foreground">Possible lesson</p>
          <h2 className="mt-1 text-base font-medium tracking-tight text-foreground">
            People chose {pattern.selectedOption} over {pattern.recommendedOption} {count} times
          </h2>
          <p className="mt-1 text-sm text-muted-foreground">
            Same decision: <span className="font-mono text-[11px] text-foreground/75">{pattern.decisionKey}</span>
          </p>
          {firstReason ? (
            <p className="mt-3 border-l-2 border-primary/35 pl-3 text-sm leading-6 text-muted-foreground">
              “{firstReason}”
            </p>
          ) : null}
          <p className="mt-3 text-xs text-muted-foreground">
            {outcomeEvidenceLabel(pattern)} {pattern.matureOutcomeEpisodeCount > 0 ? "It does not establish success." : "This is a repeat pattern, not an outcome claim."}
          </p>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            className="mt-3 -ml-2 text-primary hover:text-primary"
            aria-expanded={expanded}
            aria-controls={detailId}
            onClick={() => setExpanded((value) => !value)}
          >
            {expanded ? "Hide decisions" : `Review ${count} decisions`}
            {expanded ? <ChevronUp className="size-3.5" aria-hidden="true" /> : <ChevronDown className="size-3.5" aria-hidden="true" />}
          </Button>
          {expanded ? <div id={detailId}><PatternDetails pattern={pattern} /></div> : null}
        </div>
      </div>
    </article>
  );
}

export default function WorkspaceLearnPage() {
  const { apiBase, companyId } = useWorkspace();
  const decisionStories = useCompanyDecisionStories(apiBase, companyId);
  const patterns = useMemo(
    () => buildRecurringOverridePatterns(decisionStories.data ?? []),
    [decisionStories.data],
  );

  return (
    <section className="mx-auto w-full max-w-3xl pb-8" aria-labelledby="recurring-overrides-heading">
      <div className="border-b border-admin-border px-1 pb-6 pt-1 sm:px-0">
        <p className="font-mono text-[10px] uppercase tracking-[0.12em] text-primary">Company learning</p>
        <h1 id="recurring-overrides-heading" className="mt-2 text-2xl font-semibold tracking-tight text-foreground">
          Recurring overrides
        </h1>
        <p className="mt-2 max-w-xl text-sm leading-6 text-muted-foreground">
          When people repeatedly change the same recommendation, it appears here for review.
        </p>
      </div>

      {!companyId ? (
        <div className="py-12 text-center">
          <p className="text-sm text-muted-foreground">Select a company to see its decision patterns.</p>
        </div>
      ) : null}

      {companyId && decisionStories.isLoading ? (
        <div className="flex items-center gap-2 py-10 text-sm text-muted-foreground">
          <Loader2 className="size-4 animate-spin" aria-hidden="true" />
          Looking through recent decisions…
        </div>
      ) : null}

      {companyId && decisionStories.error ? (
        <div className="py-10" role="alert">
          <p className="text-sm font-medium text-foreground">Decision patterns could not be loaded.</p>
          <p className="mt-1 text-sm text-muted-foreground">
            No policy changed. Check that the Company OS decision record is available, then try again.
          </p>
        </div>
      ) : null}

      {companyId && !decisionStories.isLoading && !decisionStories.error && patterns.length === 0 ? (
        <div className="py-12 text-center">
          <p className="text-sm font-medium text-foreground">No repeat patterns yet.</p>
          <p className="mt-1 text-sm text-muted-foreground">
            When the same decision gets changed more than once, it will show up here.
          </p>
        </div>
      ) : null}

      {patterns.length > 0 ? (
        <div className="divide-y divide-admin-border border-b border-admin-border">
          {patterns.map((pattern, index) => <PatternRow key={pattern.id} pattern={pattern} index={index} />)}
        </div>
      ) : null}

      <div className="mt-5 flex gap-2 border-l-2 border-admin-border px-3 py-1 text-xs leading-5 text-muted-foreground">
        <ShieldCheck className="mt-0.5 size-3.5 shrink-0 text-primary" aria-hidden="true" />
        <p>Nothing changes automatically. A person reviews any possible lesson before it can enter the governed evaluation process.</p>
      </div>
    </section>
  );
}
