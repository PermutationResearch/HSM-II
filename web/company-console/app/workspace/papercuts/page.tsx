"use client";

import Link from "next/link";
import { Repeat2 } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/app/components/ui/select";
import { Skeleton } from "@/app/components/ui/skeleton";
import { WorkspacePagePattern } from "@/app/components/workspace/WorkspacePagePattern";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { companyScopedRunHref } from "@/app/lib/company-scoped-routes";
import type {
  HsmPapercutCategory,
  HsmPapercutOccurrence,
  HsmPapercutRow,
  HsmPapercutSeverity,
  HsmPapercutStatus,
} from "@/app/lib/hsm-api-types";
import {
  useHsmPapercuts,
  usePapercutOccurrences,
  usePromotePapercut,
  useResolvePapercut,
} from "@/app/lib/papercut-queries";
import { createWorkspaceRouteState } from "@/app/lib/workspace-page-contract";
import { useState } from "react";

type LifecycleFilter = "all" | HsmPapercutStatus;
type CategoryFilter = "all" | HsmPapercutCategory;
type SeverityFilter = "all" | HsmPapercutSeverity;

const LIFECYCLES: LifecycleFilter[] = ["open", "promoted", "resolved", "all"];
const CATEGORIES: CategoryFilter[] = [
  "all",
  "dead-end",
  "broken-tool",
  "flaky-command",
  "friction",
  "other",
];
const SEVERITIES: SeverityFilter[] = ["all", "critical", "high", "medium", "low", "info"];

function isLifecycleFilter(value: string): value is LifecycleFilter {
  return LIFECYCLES.some((candidate) => candidate === value);
}

function isCategoryFilter(value: string): value is CategoryFilter {
  return CATEGORIES.some((candidate) => candidate === value);
}

function isSeverityFilter(value: string): value is SeverityFilter {
  return SEVERITIES.some((candidate) => candidate === value);
}

function dateLabel(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.valueOf())
    ? value
    : date.toLocaleString(undefined, {
        month: "short",
        day: "numeric",
        year: "numeric",
        hour: "2-digit",
        minute: "2-digit",
      });
}

function titleCase(value: string): string {
  return value.replace(/-/g, " ").replace(/\b\w/g, (letter) => letter.toUpperCase());
}

function severityClass(severity: HsmPapercutSeverity): string {
  if (severity === "critical") return "border-destructive/40 text-destructive";
  if (severity === "high") return "border-[color:var(--nd-warning)]/40 text-[color:var(--nd-warning)]";
  return "text-muted-foreground";
}

function PapercutLinks({ papercut, companySlug }: { papercut: HsmPapercutRow; companySlug?: string }) {
  return (
    <div className="flex flex-wrap items-center gap-x-3 gap-y-1 font-mono text-[10px] text-muted-foreground">
      {papercut.latest_run_id && companySlug ? (
        <Link className="text-primary hover:underline" href={companyScopedRunHref(companySlug, papercut.latest_run_id)}>
          run {papercut.latest_run_id.slice(0, 8)}
        </Link>
      ) : papercut.latest_run_id ? (
        <span>run {papercut.latest_run_id.slice(0, 8)}</span>
      ) : null}
      {papercut.latest_task_id ? (
        <Link className="text-primary hover:underline" href={`/workspace/issues?focus=${encodeURIComponent(papercut.latest_task_id)}`}>
          source task {papercut.latest_task_id.slice(0, 8)}
        </Link>
      ) : null}
      {papercut.promoted_task_id ? (
        <Link className="text-primary hover:underline" href={`/workspace/issues?focus=${encodeURIComponent(papercut.promoted_task_id)}`}>
          promoted task {papercut.promoted_task_id.slice(0, 8)}
        </Link>
      ) : null}
      {papercut.latest_step_index !== null && papercut.latest_step_index !== undefined ? (
        <span>step {papercut.latest_step_index}</span>
      ) : papercut.latest_step_external_id ? (
        <span>step {papercut.latest_step_external_id}</span>
      ) : null}
      {papercut.latest_tool_call_id ? (
        <span title={papercut.latest_tool_call_id}>tool call {papercut.latest_tool_call_id.slice(0, 12)}</span>
      ) : null}
      {papercut.latest_tool_name ? <span>{papercut.latest_tool_name}</span> : null}
    </div>
  );
}

function OccurrenceLinks({ occurrence, companySlug }: { occurrence: HsmPapercutOccurrence; companySlug?: string }) {
  return (
    <div className="flex flex-wrap gap-x-3 gap-y-1 font-mono text-[10px] text-muted-foreground">
      {occurrence.run_id && companySlug ? (
        <Link className="text-primary hover:underline" href={companyScopedRunHref(companySlug, occurrence.run_id)}>
          run {occurrence.run_id.slice(0, 8)}
        </Link>
      ) : occurrence.run_id ? <span>run {occurrence.run_id.slice(0, 8)}</span> : null}
      {occurrence.task_id ? (
        <Link className="text-primary hover:underline" href={`/workspace/issues?focus=${encodeURIComponent(occurrence.task_id)}`}>
          source task {occurrence.task_id.slice(0, 8)}
        </Link>
      ) : null}
      {occurrence.step_index !== null && occurrence.step_index !== undefined ? <span>step {occurrence.step_index}</span> :
        occurrence.step_external_id ? <span>step {occurrence.step_external_id}</span> : null}
      {occurrence.tool_call_id ? <span title={occurrence.tool_call_id}>tool call {occurrence.tool_call_id.slice(0, 12)}</span> : null}
      {occurrence.tool_name ? <span>{occurrence.tool_name}</span> : null}
    </div>
  );
}

function PapercutOccurrenceHistory({
  apiBase,
  companyId,
  companySlug,
  papercut,
}: {
  apiBase: string;
  companyId: string;
  companySlug?: string;
  papercut: HsmPapercutRow;
}) {
  const [expanded, setExpanded] = useState(false);
  const history = usePapercutOccurrences(
    apiBase,
    companyId,
    expanded ? papercut.id : null,
    papercut.occurrence_count,
  );
  return (
    <div className="border-t border-admin-border/70 pt-2">
      <Button type="button" variant="ghost" size="sm" aria-expanded={expanded} onClick={() => setExpanded((value) => !value)}>
        {expanded ? "Hide" : "Show"} occurrence history ({papercut.occurrence_count})
      </Button>
      {expanded ? (
        <div className="mt-2 space-y-2 pl-2">
          {history.isLoading ? <Skeleton className="h-16 w-full" /> : null}
          {history.error ? (
            <p role="alert" className="text-xs text-destructive">
              {history.error instanceof Error ? history.error.message : "Occurrence history could not be loaded."}
            </p>
          ) : null}
          {history.data?.occurrences.map((occurrence) => (
            <div key={occurrence.id} className="border-l-2 border-admin-border pl-3 text-xs">
              <div className="flex flex-wrap gap-x-3 text-muted-foreground">
                <span>{occurrence.authenticated_actor}</span>
                <span>{dateLabel(occurrence.occurred_at)}</span>
                <span>{occurrence.severity}</span>
              </div>
              {occurrence.context ? <p className="mt-1 text-muted-foreground">{occurrence.context}</p> : null}
              <div className="mt-1"><OccurrenceLinks occurrence={occurrence} companySlug={companySlug} /></div>
            </div>
          ))}
          {history.data && history.data.occurrences.length < history.data.total ? (
            <p className="text-[10px] text-muted-foreground">
              Showing the newest {history.data.occurrences.length} of {history.data.total} occurrences.
            </p>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

export default function WorkspacePapercutsPage() {
  const { apiBase, companyId, companies } = useWorkspace();
  const companySlug = companies.find((company) => company.id === companyId)?.slug;
  const [status, setStatus] = useState<LifecycleFilter>("open");
  const [category, setCategory] = useState<CategoryFilter>("all");
  const [severity, setSeverity] = useState<SeverityFilter>("all");
  const [recurring, setRecurring] = useState(false);
  const papercutsQuery = useHsmPapercuts(apiBase, companyId, {
    status,
    category,
    severity,
    recurring,
  });
  const resolvePapercut = useResolvePapercut(apiBase, companyId ?? "");
  const promotePapercut = usePromotePapercut(apiBase, companyId ?? "");

  const papercuts = papercutsQuery.data?.papercuts ?? [];
  const stats = papercutsQuery.data?.stats;
  const mutationError = resolvePapercut.error ?? promotePapercut.error;
  const routeState = createWorkspaceRouteState({
    kind: !companyId ? "needs_input" : papercutsQuery.error ? "degraded" : "ready",
    label: !companyId ? "Needs company" : papercutsQuery.error ? "Partial" : "Ready",
    detail: !companyId
      ? "Select a company before triaging operational friction."
      : papercutsQuery.error
        ? "The papercut ledger could not be loaded. Existing Company OS evidence remains unchanged."
        : `${stats?.open ?? 0} open papercut${stats?.open === 1 ? "" : "s"}; ${stats?.recurring ?? 0} recurring.`,
    primaryAction: {
      label: "Review recurring friction",
      href: "#papercut-inbox",
      disabledReason: companyId ? undefined : "Select a company first.",
    },
    requirements: [
      { label: "Company selected", met: !!companyId },
      {
        label: "Papercut ledger reachable",
        met: !papercutsQuery.error,
        detail: papercutsQuery.error ? "Check Company OS health and pending migrations." : undefined,
      },
    ],
    evidence: [
      {
        label: "Append-only occurrences",
        available: !!stats && stats.occurrences > 0,
        detail: stats ? `${stats.occurrences} authenticated observation${stats.occurrences === 1 ? "" : "s"}` : "No observations loaded.",
      },
      {
        label: "Recurring fingerprints",
        available: !!stats && stats.recurring > 0,
        detail: stats ? `${stats.recurring} aggregate${stats.recurring === 1 ? "" : "s"} observed more than once` : undefined,
      },
    ],
    recovery: [
      { label: "Open system health", href: "/workspace/runtime", detail: "Use this if the ledger is unavailable." },
      { label: "Inspect run receipts", href: "/workspace/runs", detail: "Trace linked run evidence before disposition." },
    ],
  });

  return (
    <WorkspacePagePattern
      eyebrow="Operational evidence"
      title="Papercuts"
      description="Recurring friction captured by agents and operators. Papercuts stay separate from curated memory until evidence justifies a governed task, lesson, skill improvement, or runtime fix."
      routeState={routeState}
    >
      <section className="pc-panel overflow-hidden" aria-labelledby="papercut-signal-title">
        <div className="border-b border-admin-border px-5 py-4">
          <h2 id="papercut-signal-title" className="text-sm font-semibold text-foreground">Recurring friction</h2>
          <p className="mt-1 text-xs text-muted-foreground">Counts cover the whole company ledger, independent of the inbox filters below.</p>
        </div>
        <dl className="grid grid-cols-2 divide-x divide-y divide-admin-border sm:grid-cols-4 sm:divide-y-0">
          {[
            ["Open", stats?.open ?? 0],
            ["Recurring", stats?.recurring ?? 0],
            ["High / critical", stats?.high_priority_open ?? 0],
            ["Promoted", stats?.promoted ?? 0],
          ].map(([label, value]) => (
            <div key={label} className="px-5 py-4">
              <dt className="font-mono text-[10px] uppercase tracking-[0.08em] text-muted-foreground">{label}</dt>
              <dd className="mt-1 text-2xl font-semibold tabular-nums text-foreground">{value}</dd>
            </div>
          ))}
        </dl>
      </section>

      <Card id="papercut-inbox" className="pc-panel scroll-mt-24 border-admin-border">
        <CardHeader className="border-b border-admin-border pb-4">
          <CardTitle className="text-base">Papercuts inbox</CardTitle>
          <CardDescription>Filter aggregates, inspect provenance, then resolve or promote open evidence.</CardDescription>
          <div className="grid gap-2 pt-3 sm:grid-cols-2 xl:grid-cols-[180px_210px_180px_auto]">
            <label className="space-y-1 font-mono text-[10px] uppercase tracking-[0.08em] text-muted-foreground">
              Lifecycle
              <Select value={status} onValueChange={(value) => { if (isLifecycleFilter(value)) setStatus(value); }}>
                <SelectTrigger size="sm" aria-label="Lifecycle filter"><SelectValue /></SelectTrigger>
                <SelectContent>
                  {LIFECYCLES.map((value) => (
                    <SelectItem key={value} value={value}>{titleCase(value)}</SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </label>
            <label className="space-y-1 font-mono text-[10px] uppercase tracking-[0.08em] text-muted-foreground">
              Category
              <Select value={category} onValueChange={(value) => { if (isCategoryFilter(value)) setCategory(value); }}>
                <SelectTrigger size="sm" aria-label="Category filter"><SelectValue /></SelectTrigger>
                <SelectContent>
                  {CATEGORIES.map((value) => <SelectItem key={value} value={value}>{titleCase(value)}</SelectItem>)}
                </SelectContent>
              </Select>
            </label>
            <label className="space-y-1 font-mono text-[10px] uppercase tracking-[0.08em] text-muted-foreground">
              Severity
              <Select value={severity} onValueChange={(value) => { if (isSeverityFilter(value)) setSeverity(value); }}>
                <SelectTrigger size="sm" aria-label="Severity filter"><SelectValue /></SelectTrigger>
                <SelectContent>
                  {SEVERITIES.map((value) => <SelectItem key={value} value={value}>{titleCase(value)}</SelectItem>)}
                </SelectContent>
              </Select>
            </label>
            <div className="flex items-end">
              <Button
                type="button"
                variant={recurring ? "secondary" : "outline"}
                size="sm"
                aria-pressed={recurring}
                onClick={() => setRecurring((value) => !value)}
              >
                <Repeat2 aria-hidden />
                Recurring only
              </Button>
            </div>
          </div>
        </CardHeader>
        <CardContent className="px-0">
          {!companyId ? (
            <p className="px-5 py-8 text-sm text-muted-foreground">Select a company to open its papercut inbox.</p>
          ) : papercutsQuery.isLoading ? (
            <div className="space-y-2 px-5 py-5">
              {Array.from({ length: 4 }).map((_, index) => <Skeleton key={index} className="h-28 w-full" />)}
            </div>
          ) : papercutsQuery.error ? (
            <p role="alert" className="m-5 border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive">
              {papercutsQuery.error instanceof Error ? papercutsQuery.error.message : "Papercuts could not be loaded."}
            </p>
          ) : papercuts.length === 0 ? (
            <div className="px-5 py-10">
              <p className="text-sm font-medium text-foreground">No papercuts match this view.</p>
              <p className="mt-1 text-sm text-muted-foreground">Broaden the filters, or let agents record friction with the company_papercut tool.</p>
            </div>
          ) : (
            <div className="divide-y divide-admin-border">
              {papercuts.map((papercut) => {
                const resolving = resolvePapercut.isPending && resolvePapercut.variables?.papercutId === papercut.id;
                const promoting = promotePapercut.isPending && promotePapercut.variables?.papercutId === papercut.id;
                return (
                  <article key={papercut.id} className="grid gap-4 px-5 py-5 lg:grid-cols-[minmax(0,1fr)_220px]">
                    <div className="min-w-0 space-y-3">
                      <div className="flex flex-wrap items-center gap-2">
                        <Badge variant="outline" className={severityClass(papercut.severity)}>{papercut.severity}</Badge>
                        <Badge variant="secondary">{titleCase(papercut.category)}</Badge>
                        <Badge variant="outline">{papercut.status}</Badge>
                        <span className="font-mono text-[10px] text-muted-foreground">
                          {papercut.occurrence_count} occurrence{papercut.occurrence_count === 1 ? "" : "s"}
                        </span>
                      </div>
                      <div>
                        <h3 className="text-sm font-semibold leading-5 text-foreground">{papercut.summary}</h3>
                        {papercut.latest_context ? <p className="mt-1 max-w-4xl text-sm leading-5 text-muted-foreground">{papercut.latest_context}</p> : null}
                      </div>
                      <PapercutLinks papercut={papercut} companySlug={companySlug} />
                      <div className="flex flex-wrap gap-x-4 gap-y-1 font-mono text-[10px] text-muted-foreground">
                        <span title={papercut.fingerprint}>fingerprint {papercut.fingerprint.slice(0, 12)}</span>
                        <span>opened by {papercut.opened_by} · {dateLabel(papercut.first_seen_at)}</span>
                        <span>last observed by {papercut.last_observed_by} · {dateLabel(papercut.last_seen_at)}</span>
                      </div>
                      {papercut.status === "resolved" && papercut.resolved_by ? (
                        <p className="text-xs text-muted-foreground">
                          Resolved by {papercut.resolved_by}{papercut.resolved_at ? ` · ${dateLabel(papercut.resolved_at)}` : ""}
                          {papercut.resolution_note ? ` — ${papercut.resolution_note}` : ""}
                        </p>
                      ) : null}
                      <PapercutOccurrenceHistory
                        apiBase={apiBase}
                        companyId={companyId}
                        companySlug={companySlug}
                        papercut={papercut}
                      />
                    </div>
                    <div className="flex items-start gap-2 lg:justify-end">
                      {papercut.status === "open" ? (
                        <>
                          <Button
                            size="sm"
                            disabled={resolving || promoting}
                            onClick={() => promotePapercut.mutate({ papercutId: papercut.id })}
                          >
                            {promoting ? "Promoting…" : "Promote to task"}
                          </Button>
                          <Button
                            variant="outline"
                            size="sm"
                            disabled={resolving || promoting}
                            onClick={() => resolvePapercut.mutate({ papercutId: papercut.id })}
                          >
                            {resolving ? "Resolving…" : "Resolve"}
                          </Button>
                        </>
                      ) : papercut.promoted_task_id ? (
                        <Button variant="outline" size="sm" asChild>
                          <Link href={`/workspace/issues?focus=${encodeURIComponent(papercut.promoted_task_id)}`}>Open task</Link>
                        </Button>
                      ) : null}
                    </div>
                  </article>
                );
              })}
            </div>
          )}
          <p aria-live="polite" className="px-5 text-xs text-destructive">
            {mutationError instanceof Error ? mutationError.message : ""}
          </p>
        </CardContent>
      </Card>
    </WorkspacePagePattern>
  );
}
