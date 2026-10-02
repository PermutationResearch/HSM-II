"use client";

import { useMemo, useState } from "react";
import Link from "next/link";
import { ArrowUpRight, Check, CircleAlert, Search, X } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { Input } from "@/app/components/ui/input";
import { RunGridChart } from "@/app/components/console/RunTimelineChart";
import { companyScopedRunHref } from "@/app/lib/company-scoped-routes";
import { buildVerifiedTaskRun, type VerifiedRunStatus } from "@/app/lib/verified-task-run";
import type { AgentRunRecord } from "@/app/lib/runtime-contract";
import { isStringValue } from "@/app/lib/json-value";

type EvidenceFilter = "all" | "complete" | "gaps";
type StatusFilter = "all" | VerifiedRunStatus;

const STATUS_OPTIONS: Array<{ value: VerifiedRunStatus; label: string }> = [
  { value: "queued", label: "Queued" },
  { value: "running", label: "Running" },
  { value: "blocked", label: "Blocked" },
  { value: "needs_approval", label: "Needs approval" },
  { value: "succeeded", label: "Succeeded" },
  { value: "failed", label: "Failed" },
];

const REQUIRED_EVIDENCE_KINDS = new Set([
  "prompt",
  "plan",
  "actions",
  "command_output",
  "files_touched",
  "browser_proof",
  "final_summary",
]);

function parseStatusFilter(value: string): StatusFilter {
  return STATUS_OPTIONS.find((option) => option.value === value)?.value ?? "all";
}

function parseEvidenceFilter(value: string): EvidenceFilter {
  if (value === "complete" || value === "gaps") return value;
  return "all";
}

function statusVariant(status: VerifiedRunStatus): "default" | "secondary" | "destructive" | "outline" {
  if (status === "succeeded") return "default";
  if (status === "running") return "secondary";
  if (status === "failed") return "destructive";
  return "outline";
}

function statusLabel(status: VerifiedRunStatus): string {
  return STATUS_OPTIONS.find((option) => option.value === status)?.label ?? status;
}

function EvidenceMark({ present }: { present: boolean }) {
  const Icon = present ? Check : CircleAlert;
  return (
    <Icon
      aria-hidden="true"
      className={present ? "size-3.5 text-emerald-400" : "size-3.5 text-amber-400"}
      strokeWidth={1.8}
    />
  );
}

export function VerifiedRunExplorer({
  runs,
  companySlug,
}: {
  runs: AgentRunRecord[];
  companySlug: string;
}) {
  const [query, setQuery] = useState("");
  const [statusFilter, setStatusFilter] = useState<StatusFilter>("all");
  const [evidenceFilter, setEvidenceFilter] = useState<EvidenceFilter>("all");
  const [selectedRunId, setSelectedRunId] = useState<string | null>(null);

  const indexedRuns = useMemo(
    () =>
      runs.flatMap((run) => {
        if (!run.id) return [];
        return [{
          id: run.id,
          run,
          verified: buildVerifiedTaskRun(run, []),
        }];
      }),
    [runs],
  );

  const filteredRuns = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return indexedRuns.filter(({ id, run, verified }) => {
      if (statusFilter !== "all" && verified.status !== statusFilter) return false;
      if (evidenceFilter === "complete" && verified.missingEvidence.length > 0) return false;
      if (evidenceFilter === "gaps" && verified.missingEvidence.length === 0) return false;
      if (!needle) return true;
      return [id, run.task_id, run.status, run.summary, verified.prompt, verified.finalSummary]
        .some((value) => isStringValue(value) && value.toLowerCase().includes(needle));
    });
  }, [evidenceFilter, indexedRuns, query, statusFilter]);

  const selectedRun =
    filteredRuns.find((item) => item.id === selectedRunId) ?? filteredRuns[0] ?? null;
  const missingCount = indexedRuns.filter((item) => item.verified.missingEvidence.length > 0).length;
  const openCount = indexedRuns.filter((item) =>
    item.verified.status === "queued" || item.verified.status === "running" || item.verified.status === "blocked" || item.verified.status === "needs_approval",
  ).length;
  const hasFilters = query.trim().length > 0 || statusFilter !== "all" || evidenceFilter !== "all";
  // The chart and list intentionally use the same filtered rows.
  const chartRuns = filteredRuns.map(({ run }) => run);

  return (
    <Card className="pc-panel border-admin-border">
      <CardHeader className="pb-3">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div>
            <CardTitle className="text-base">Run explorer</CardTitle>
            <CardDescription className="mt-1 max-w-2xl">
              Search recent receipts, narrow by outcome or required evidence, then select a run to inspect its proof.
            </CardDescription>
          </div>
          <p className="font-mono text-[10px] uppercase tracking-[0.08em] text-muted-foreground" aria-live="polite">
            {filteredRuns.length} / {indexedRuns.length} shown
          </p>
        </div>
      </CardHeader>

      <CardContent className="space-y-5">
        <div className="flex flex-wrap gap-x-5 gap-y-1 border-y border-admin-border/70 py-2 font-mono text-[10px] uppercase tracking-[0.06em] text-muted-foreground">
          <span>{indexedRuns.length} indexed</span>
          <span>{openCount} queued, active, or waiting</span>
          <span>{missingCount} with evidence gaps</span>
        </div>

        <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-[minmax(15rem,1fr)_12rem_12rem_auto] xl:items-end">
          <label className="space-y-1.5 text-[11px] text-muted-foreground">
            <span className="font-mono uppercase tracking-[0.08em]">Search receipts</span>
            <span className="relative block">
              <Search aria-hidden="true" className="absolute left-3 top-1/2 size-3.5 -translate-y-1/2 text-muted-foreground" />
              <Input
                value={query}
                onChange={(event) => setQuery(event.currentTarget.value)}
                placeholder="Summary, task ID, run ID…"
                className="h-9 pl-9"
              />
            </span>
          </label>

          <label className="space-y-1.5 text-[11px] text-muted-foreground">
            <span className="font-mono uppercase tracking-[0.08em]">Outcome</span>
            <select
              value={statusFilter}
              onChange={(event) => setStatusFilter(parseStatusFilter(event.currentTarget.value))}
              className="h-9 w-full rounded-md border border-input bg-background px-3 text-sm text-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
            >
              <option value="all">All outcomes</option>
              {STATUS_OPTIONS.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
            </select>
          </label>

          <label className="space-y-1.5 text-[11px] text-muted-foreground">
            <span className="font-mono uppercase tracking-[0.08em]">Required evidence</span>
            <select
              value={evidenceFilter}
              onChange={(event) => setEvidenceFilter(parseEvidenceFilter(event.currentTarget.value))}
              className="h-9 w-full rounded-md border border-input bg-background px-3 text-sm text-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
            >
              <option value="all">Any coverage</option>
              <option value="complete">Complete</option>
              <option value="gaps">Has gaps</option>
            </select>
          </label>

          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={!hasFilters}
            onClick={() => {
              setQuery("");
              setStatusFilter("all");
              setEvidenceFilter("all");
            }}
            className="h-9 justify-self-start xl:justify-self-end"
          >
            <X aria-hidden="true" className="mr-1.5 size-3.5" />
            Clear filters
          </Button>
        </div>

        <section aria-labelledby="run-duration-heading" className="space-y-2 border-t border-admin-border/70 pt-4">
          <div className="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1">
            <h3 id="run-duration-heading" className="font-mono text-[10px] uppercase tracking-[0.08em] text-muted-foreground">
              Duration map
            </h3>
            <p className="text-[11px] text-muted-foreground">Select a run below to inspect its evidence; open a full receipt for the event timeline.</p>
          </div>
          {filteredRuns.length > 0 ? (
            <RunGridChart runs={chartRuns} companySlug={companySlug} />
          ) : (
            <p className="py-3 text-xs text-muted-foreground">
              {indexedRuns.length === 0
                ? "No run receipts have been recorded for this company yet."
                : "No runs match these filters; the duration map is filtered with the receipt list."}
            </p>
          )}
        </section>

        <div className="grid gap-4 border-t border-admin-border/70 pt-4 xl:grid-cols-[minmax(0,1.25fr)_minmax(18rem,0.75fr)]">
          <section aria-label="Run receipts" className="min-w-0 space-y-2">
            <div className="flex items-baseline justify-between gap-3">
              <h3 className="font-mono text-[10px] uppercase tracking-[0.08em] text-muted-foreground">Receipts</h3>
              <span className="font-mono text-[10px] text-muted-foreground">{filteredRuns.length} result{filteredRuns.length === 1 ? "" : "s"}</span>
            </div>

            {filteredRuns.length === 0 ? (
              <div className="border border-dashed border-admin-border px-4 py-7 text-center">
                <p className="text-sm font-medium text-foreground">No runs match these filters.</p>
                <p className="mt-1 text-xs text-muted-foreground">Clear a filter or search a different task or run ID.</p>
              </div>
            ) : (
              <div className="max-h-[34rem] space-y-1 overflow-y-auto pr-1">
                {filteredRuns.map(({ id, run, verified }) => {
                  const active = selectedRun?.id === id;
                  return (
                    <button
                      key={id}
                      type="button"
                      aria-pressed={active}
                      aria-label={`Select ${statusLabel(verified.status)} run ${id.slice(0, 8)}`}
                      onClick={() => setSelectedRunId(id)}
                      className={[
                        "grid w-full grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-3 border px-3 py-2.5 text-left transition-colors",
                        "focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-primary",
                        active ? "border-primary/50 bg-primary/[0.06]" : "border-admin-border/70 hover:border-admin-border hover:bg-white/[0.025]",
                      ].join(" ")}
                    >
                      <Badge variant={statusVariant(verified.status)} className="min-w-[5.4rem] justify-center font-mono text-[9px]">
                        {statusLabel(verified.status)}
                      </Badge>
                      <span className="min-w-0">
                        <span className="block truncate text-xs font-medium text-foreground">
                          {verified.finalSummary ?? verified.prompt ?? `Run ${id.slice(0, 8)}`}
                        </span>
                        <span className="mt-1 block truncate font-mono text-[9px] text-muted-foreground">
                          run {id.slice(0, 8)}{run.task_id ? ` · task ${run.task_id.slice(0, 8)}` : ""}
                        </span>
                      </span>
                      <span className={verified.missingEvidence.length > 0 ? "font-mono text-[9px] text-amber-400" : "font-mono text-[9px] text-emerald-400"}>
                        {verified.missingEvidence.length > 0 ? `${verified.missingEvidence.length} gaps` : "complete"}
                      </span>
                    </button>
                  );
                })}
              </div>
            )}
          </section>

          <aside id="run-explorer-selection" aria-label="Selected run details" className="min-w-0 border-t border-admin-border/70 pt-4 xl:border-l xl:border-t-0 xl:pl-4 xl:pt-0">
            {selectedRun ? (
              <div className="space-y-4">
                <div className="flex flex-wrap items-start justify-between gap-3">
                  <div>
                    <p className="font-mono text-[9px] uppercase tracking-[0.1em] text-muted-foreground">Selected receipt</p>
                    <p className="mt-1 font-mono text-xs text-foreground">{selectedRun.id}</p>
                  </div>
                  <Badge variant={statusVariant(selectedRun.verified.status)} className="font-mono text-[9px]">
                    {statusLabel(selectedRun.verified.status)}
                  </Badge>
                </div>

                <div>
                  <h3 className="text-sm font-medium leading-snug text-foreground">
                    {selectedRun.verified.finalSummary ?? selectedRun.verified.prompt ?? "Run summary not recorded"}
                  </h3>
                  {selectedRun.verified.prompt ? (
                    <p className="mt-2 line-clamp-4 whitespace-pre-wrap text-xs leading-relaxed text-muted-foreground">
                      {selectedRun.verified.prompt}
                    </p>
                  ) : null}
                </div>

                <div className="flex flex-wrap gap-x-4 gap-y-1 border-y border-admin-border/70 py-2 font-mono text-[9px] text-muted-foreground">
                  <span>task {selectedRun.run.task_id ?? "not linked"}</span>
                  <span>{selectedRun.verified.missingEvidence.length} required gaps</span>
                </div>

                <div>
                  <h4 className="mb-2 font-mono text-[9px] uppercase tracking-[0.08em] text-muted-foreground">Evidence captured</h4>
                  <ul className="space-y-2">
                    {selectedRun.verified.evidence
                      .filter((item) =>
                        REQUIRED_EVIDENCE_KINDS.has(item.kind) ||
                        (item.kind === "approval_record" && (item.present || selectedRun.verified.missingEvidence.includes("approval_record"))),
                      )
                      .map((item) => (
                        <li key={item.kind} className="grid grid-cols-[auto_minmax(0,1fr)_auto] items-start gap-x-2 text-xs">
                          <EvidenceMark present={item.present} />
                          <span className="min-w-0">
                            <span className="block text-foreground">{item.label}</span>
                            {!item.present ? <span className="mt-0.5 block leading-relaxed text-muted-foreground">{item.detail}</span> : null}
                          </span>
                          <span className={item.present ? "font-mono text-[8px] uppercase text-emerald-400" : "font-mono text-[8px] uppercase text-amber-400"}>
                            {item.present ? "captured" : "missing"}
                          </span>
                        </li>
                      ))}
                  </ul>
                </div>

                <Link
                  href={companyScopedRunHref(companySlug, selectedRun.id)}
                  className="inline-flex items-center gap-1.5 text-xs font-medium text-primary underline-offset-4 hover:underline focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-primary"
                >
                  Open full receipt <ArrowUpRight aria-hidden="true" className="size-3.5" />
                </Link>
              </div>
            ) : (
              <div className="flex min-h-48 flex-col items-center justify-center text-center">
                <p className="text-sm font-medium text-foreground">No receipt selected</p>
                <p className="mt-1 max-w-xs text-xs leading-relaxed text-muted-foreground">
                  {indexedRuns.length === 0 ? "A run receipt will appear here after Company OS records an agent run." : "Choose a matching run to inspect its status and required evidence."}
                </p>
              </div>
            )}
          </aside>
        </div>
      </CardContent>
    </Card>
  );
}
