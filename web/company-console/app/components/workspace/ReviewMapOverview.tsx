"use client";

import { useMemo, useState } from "react";
import { AlertTriangle, CheckCircle2, CircleDot, Eye, ListChecks, ShieldAlert } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import {
  type ReviewFocus,
  type ReviewFocusStatus,
  type ReviewMapPacket,
  type ReviewReadinessPacket,
  riskOrderedFocuses,
} from "./workspace-diff-review-model";

const RISK_STYLE = {
  critical: "border-rose-500/50 text-rose-700 dark:text-rose-300",
  high: "border-orange-500/50 text-orange-700 dark:text-orange-300",
  medium: "border-amber-500/50 text-amber-700 dark:text-amber-300",
  low: "border-sky-500/50 text-sky-700 dark:text-sky-300",
} as const;

type ReviewMapOverviewProps = {
  packet: ReviewMapPacket;
  readiness: ReviewReadinessPacket | null;
  readinessError: string | null;
  activeFocusId: string | null;
  updating: boolean;
  updateError: string | null;
  onSelectFocus: (focus: ReviewFocus) => void;
  onUpdateProgress: (focus: ReviewFocus, status: ReviewFocusStatus, reason?: string) => Promise<void>;
  onOpenFullDiff: () => void;
};

export function ReviewMapOverview({
  packet,
  readiness,
  readinessError,
  activeFocusId,
  updating,
  updateError,
  onSelectFocus,
  onUpdateProgress,
  onOpenFullDiff,
}: ReviewMapOverviewProps) {
  const [ignoreReason, setIgnoreReason] = useState("");
  const focuses = useMemo(() => riskOrderedFocuses(packet.review_map.focuses), [packet.review_map.focuses]);
  const progress = useMemo(
    () => new Map(packet.progress.map((entry) => [entry.focus_id, entry])),
    [packet.progress],
  );
  const reviewed = focuses.filter((focus) => progress.get(focus.id)?.status === "reviewed").length;
  const active = focuses.find((focus) => focus.id === activeFocusId) ?? focuses[0];
  const activeProgress = active ? progress.get(active.id)?.status ?? "todo" : "todo";

  return (
    <section className="space-y-4" aria-labelledby="review-map-heading">
      <div className="grid gap-3 border border-admin-border bg-card p-4 lg:grid-cols-[minmax(0,1fr)_auto]">
        <div>
          <div className="flex flex-wrap items-center gap-2">
            <ListChecks className="size-4 text-primary" />
            <h2 id="review-map-heading" className="text-base font-semibold">Review Map</h2>
            <Badge variant="outline">advisory</Badge>
            {!packet.proof_fresh ? <Badge variant="outline" className="border-rose-500/50 text-rose-600">stale</Badge> : null}
          </div>
          <p className="mt-2 text-sm text-muted-foreground">{packet.review_map.summary}</p>
          <div className="mt-3 flex flex-wrap gap-2 text-xs">
            <Badge variant="secondary">{packet.review_map.change_type}</Badge>
            <Badge variant="secondary">Blast radius: {packet.review_map.blast_radius}</Badge>
            <Badge variant="outline">{reviewed}/{focuses.length} reviewed</Badge>
            <Badge variant="outline">{packet.review_map.coverage.uncovered_hunks.length} uncovered hunks</Badge>
          </div>
        </div>
        <Button type="button" variant="outline" className="gap-2 self-start" onClick={onOpenFullDiff}>
          <Eye className="size-4" />Open authoritative Full Diff
        </Button>
      </div>

      {!packet.proof_fresh ? (
        <div role="alert" className="flex gap-2 border border-rose-500/40 bg-rose-500/10 p-3 text-sm text-rose-700 dark:text-rose-200">
          <ShieldAlert className="mt-0.5 size-4 shrink-0" />This map no longer matches the artifact proof. Do not use it for decision support; inspect Full Diff.
        </div>
      ) : null}

      <section className="space-y-3 border border-admin-border bg-card p-4" aria-labelledby="readiness-heading">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h3 id="readiness-heading" className="text-sm font-semibold">Decision readiness</h3>
            <p className="text-xs text-muted-foreground">Categorical evidence status only—never a model confidence or approval.</p>
          </div>
          {readiness ? (
            <Badge variant="outline" className={readiness.readiness.no_known_blockers ? "border-emerald-500/50 text-emerald-600" : "border-amber-500/50 text-amber-700 dark:text-amber-200"}>
              {readiness.readiness.no_known_blockers ? "no known blockers" : `${readiness.readiness.blocking_reasons.length} blockers`}
            </Badge>
          ) : <Badge variant="outline">not generated</Badge>}
        </div>
        {readinessError ? <p role="alert" className="text-xs text-amber-700 dark:text-amber-200">{readinessError}</p> : null}
        {readiness ? (
          <>
            <div className="grid gap-2 sm:grid-cols-2 xl:grid-cols-4">
              {[
                ["Artifact proof", readiness.proof_fresh ? "fresh" : "stale"],
                ["Acceptance criteria", readiness.readiness.acceptance_criteria.state],
                ["Tests and gates", readiness.readiness.tests_and_gates.state],
                ["Independent verification", readiness.readiness.independent_verification],
                ["Required rules", readiness.readiness.rule_requirements_satisfied ? "passed" : "unsatisfied"],
                ["High-risk focuses", readiness.readiness.high_risk_focuses_reviewed ? "reviewed" : "unreviewed"],
                ["Rollback evidence", readiness.readiness.rollback_evidence],
                ["External delivery", readiness.readiness.external_delivery.state],
              ].map(([label, state]) => (
                <div key={label} className="border border-admin-border bg-muted/20 p-2">
                  <p className="text-[10px] uppercase tracking-wide text-muted-foreground">{label}</p>
                  <p className="mt-1 text-xs font-semibold">{state}</p>
                </div>
              ))}
            </div>
            {readiness.readiness.blocking_reasons.length ? (
              <div role="status" className="border border-amber-500/40 bg-amber-500/10 p-3">
                <p className="text-xs font-semibold">Visible blockers</p>
                <ul className="mt-1 list-disc pl-5 text-xs text-muted-foreground">
                  {readiness.readiness.blocking_reasons.map((reason) => <li key={reason}>{reason.replaceAll("_", " ")}</li>)}
                </ul>
              </div>
            ) : null}
            <p className="text-[11px] text-muted-foreground">Scalar confidence: intentionally absent · authority: intelligence only · Full Diff authoritative.</p>
          </>
        ) : (
          <p className="text-xs text-muted-foreground">No exact-scope typed evidence snapshot exists yet. Missing readiness is visible and does not block Full Diff review.</p>
        )}
      </section>

      <div className="grid gap-4 lg:grid-cols-[minmax(260px,0.72fr)_minmax(0,1.28fr)]">
        <nav aria-label="Risk-ordered review focuses" className="space-y-2">
          {focuses.map((focus, index) => {
            const state = progress.get(focus.id)?.status ?? "todo";
            const selected = focus.id === active?.id;
            return (
              <button
                key={focus.id}
                type="button"
                aria-current={selected ? "step" : undefined}
                onClick={() => { onSelectFocus(focus); setIgnoreReason(""); }}
                className={`w-full border p-3 text-left transition-colors motion-reduce:transition-none ${selected ? "border-primary bg-primary/5" : "border-admin-border bg-card hover:bg-muted/30"}`}
              >
                <div className="flex items-start justify-between gap-2">
                  <span className="text-sm font-semibold">{index + 1}. {focus.title}</span>
                  <Badge variant="outline" className={RISK_STYLE[focus.risk]}>{focus.risk}</Badge>
                </div>
                <p className="mt-1 line-clamp-2 text-xs text-muted-foreground">{focus.logical_flow}</p>
                <div className="mt-2 flex items-center gap-1 text-[11px] text-muted-foreground">
                  {state === "reviewed" ? <CheckCircle2 className="size-3 text-emerald-500" /> : <CircleDot className="size-3" />}
                  {state.replace("_", " ")} · {focus.hunk_refs.length} exact hunk{focus.hunk_refs.length === 1 ? "" : "s"}
                </div>
              </button>
            );
          })}
        </nav>

        {active ? (
          <article className="space-y-4 border border-admin-border bg-card p-4" aria-live="polite">
            <div className="flex flex-wrap items-start justify-between gap-2">
              <div>
                <p className="pc-page-eyebrow">{active.logical_flow}</p>
                <h3 className="text-base font-semibold">{active.title}</h3>
              </div>
              <Badge variant="outline" className={RISK_STYLE[active.risk]}>{active.risk} risk</Badge>
            </div>
            <p className="text-sm text-muted-foreground">{active.explanation}</p>
            <div>
              <h4 className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">Why this is risky</h4>
              <ul className="mt-2 list-disc space-y-1 pl-5 text-sm">
                {active.risk_reasons.map((reason) => <li key={reason}>{reason}</li>)}
              </ul>
            </div>
            {active.reviewer_questions.length ? (
              <div>
                <h4 className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">Reviewer questions</h4>
                <ul className="mt-2 list-disc space-y-1 pl-5 text-sm">
                  {active.reviewer_questions.map((question) => <li key={question}>{question}</li>)}
                </ul>
              </div>
            ) : null}
            <div className="flex flex-wrap gap-2">
              <Button size="sm" variant="outline" disabled={updating || activeProgress === "in_progress"} onClick={() => onUpdateProgress(active, "in_progress")}>Start review</Button>
              <Button size="sm" disabled={updating || activeProgress === "reviewed"} onClick={() => onUpdateProgress(active, "reviewed")}>Mark reviewed</Button>
              <Button size="sm" variant="ghost" disabled={updating || activeProgress === "todo"} onClick={() => onUpdateProgress(active, "todo")}>Reset to todo</Button>
              <Button size="sm" variant="secondary" onClick={() => onSelectFocus(active)}>Inspect exact hunks</Button>
            </div>
            <div className="grid gap-2 sm:grid-cols-[minmax(0,1fr)_auto]">
              <Input aria-label="Reason for ignoring this review focus" value={ignoreReason} onChange={(event) => setIgnoreReason(event.target.value)} placeholder="Explicit reason required to ignore" maxLength={4096} />
              <Button size="sm" variant="outline" disabled={updating || !ignoreReason.trim()} onClick={() => onUpdateProgress(active, "ignored", ignoreReason)}>Ignore with reason</Button>
            </div>
            {updateError ? <p role="alert" className="flex gap-2 text-xs text-amber-700 dark:text-amber-200"><AlertTriangle className="size-3 shrink-0" />{updateError}</p> : null}
            <p className="text-xs text-muted-foreground">Progress records reviewer attention only. It cannot approve, reject, satisfy a gate, or mutate the task.</p>
          </article>
        ) : null}
      </div>

      {packet.review_map.coverage.uncovered_hunks.length || packet.review_map.coverage.uncovered_files.length ? (
        <section className="border border-amber-500/40 bg-amber-500/10 p-4" aria-labelledby="uncovered-heading">
          <h3 id="uncovered-heading" className="text-sm font-semibold">Explicitly uncovered by the Review Map</h3>
          <p className="mt-1 text-xs text-muted-foreground">These remain visible in Full Diff and must not be mistaken for reviewed content.</p>
          <div className="mt-2 flex flex-wrap gap-2">
            {packet.review_map.coverage.uncovered_files.map((file) => <Badge key={file} variant="outline" className="font-mono">{file}</Badge>)}
            {packet.review_map.coverage.uncovered_hunks.map((hunk) => <Badge key={hunk} variant="outline" className="font-mono">{hunk.slice(0, 18)}…</Badge>)}
          </div>
        </section>
      ) : null}
    </section>
  );
}
