"use client";

import Link from "next/link";
import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ArrowUpRight, Check, CircleAlert, Clock3, Eye, RefreshCw, X } from "lucide-react";

import { Button } from "@/app/components/ui/button";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { companyOsUrl } from "@/app/lib/company-api-url";
import { isRecordValue, isStringValue, type JsonValue } from "@/app/lib/json-value";

type RankingFactors = {
  impact: number;
  urgency: number;
  confidence: number;
  effort: number;
  risk: number;
};

type Opportunity = {
  id: string;
  kind: string;
  title: string;
  summary: string;
  source: string;
  evidence_refs: string[];
  owner_persona?: string | null;
  priority: number;
  next_action: string;
  requires_human: boolean;
  ranking_factors: RankingFactors;
  created_at: string;
};

type RadarResponse = {
  schema: string;
  opportunities: Opportunity[];
  summary: { count: number; proposal_only: boolean };
  generated_at: string;
};

const RADAR_SCHEMA = "company_os.outcome_radar.v1";

function isOpportunity(value: JsonValue): value is Opportunity {
  if (!isRecordValue(value)) return false;
  const factors = value.ranking_factors;
  return isStringValue(value.id)
    && isStringValue(value.kind)
    && isStringValue(value.title)
    && isStringValue(value.summary)
    && isStringValue(value.source)
    && Array.isArray(value.evidence_refs)
    && typeof value.priority === "number"
    && isStringValue(value.next_action)
    && typeof value.requires_human === "boolean"
    && isRecordValue(factors)
    && typeof factors.impact === "number"
    && typeof factors.urgency === "number"
    && typeof factors.confidence === "number"
    && typeof factors.effort === "number"
    && typeof factors.risk === "number";
}

function isRadarResponse(value: JsonValue): value is RadarResponse {
  if (!isRecordValue(value) || !Array.isArray(value.opportunities)) return false;
  const summary = value.summary;
  return value.schema === RADAR_SCHEMA
    && value.opportunities.every(isOpportunity)
    && isRecordValue(summary)
    && typeof summary.count === "number"
    && summary.proposal_only === true
    && isStringValue(value.generated_at);
}

function kindLabel(kind: string): string {
  return kind.replaceAll("_", " ");
}

function factorLabel(value: number): string {
  if (value >= 0.8) return "High";
  if (value >= 0.55) return "Medium";
  return "Low";
}

function factorTone(value: number): string {
  if (value >= 0.8) return "text-money";
  if (value >= 0.55) return "text-foreground";
  return "text-muted-foreground";
}

/** Rank numerals: top 3 amber, the rest muted. Color only, no medals. */
function rankClass(index: number): string {
  return index < 3 ? "pc-rank pc-rank--top" : "pc-rank";
}

function timeLabel(value: string): string {
  const date = new Date(value);
  if (Number.isNaN(date.valueOf())) return value;
  return date.toLocaleString(undefined, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
}

function responseError(value: JsonValue, fallback: string): string {
  if (isRecordValue(value) && isStringValue(value.error)) return value.error;
  return fallback;
}

function taskIdFromDecision(value: JsonValue): string | null {
  return isRecordValue(value) && isStringValue(value.task_id) ? value.task_id : null;
}

function RadarFactors({ factors }: { factors: RankingFactors }) {
  const rows = [
    ["Impact", factors.impact],
    ["Urgency", factors.urgency],
    ["Confidence", factors.confidence],
    ["Effort", factors.effort],
    ["Risk", factors.risk],
  ] as const;
  return (
    <dl className="grid grid-cols-3 gap-x-5 gap-y-2 sm:grid-cols-5">
      {rows.map(([label, value]) => (
        <div key={label}>
          <dt className="nd-label">{label}</dt>
          <dd className={`mt-0.5 text-[12px] font-medium leading-[18px] ${factorTone(value)}`}>{factorLabel(value)}</dd>
        </div>
      ))}
    </dl>
  );
}

/** Leaderboard columns: rank | opportunity | priority | status | actions. */
const RADAR_GRID = "grid gap-x-4 gap-y-3 grid-cols-[32px_minmax(0,1fr)] lg:grid-cols-[48px_minmax(0,1fr)_88px_140px_176px]";

function OpportunityRow({
  opportunity,
  index,
  onAccept,
  onDismiss,
  busy,
}: {
  opportunity: Opportunity;
  index: number;
  onAccept: (opportunity: Opportunity) => void;
  onDismiss: (opportunity: Opportunity) => void;
  busy: boolean;
}) {
  return (
    <li className={`pc-table-row ${RADAR_GRID} items-start py-4`}>
      <span className={`${rankClass(index)} pt-0.5`}><span className="sr-only">Rank </span>{index + 1}</span>
      <div className="min-w-0">
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
          <span className="text-[10px] font-semibold uppercase tracking-[0.06em] text-mint">{kindLabel(opportunity.kind)}</span>
          <span className="text-[11px] text-muted-foreground">{opportunity.source.replaceAll("_", " ")}</span>
          <span className="inline-flex items-center gap-1 text-[11px] text-muted-foreground"><Clock3 className="size-3" aria-hidden />{timeLabel(opportunity.created_at)}</span>
        </div>
        <h2 className="mt-1.5 max-w-3xl text-[14px] font-semibold leading-5 text-foreground">{opportunity.title}</h2>
        <p className="mt-1 max-w-3xl text-[12px] leading-[18px] text-muted-foreground">{opportunity.summary}</p>
        <p className="mt-2 text-[12px] font-medium leading-[18px] text-foreground">Next: <span className="font-normal text-muted-foreground">{opportunity.next_action}</span></p>
        <div className="mt-3"><RadarFactors factors={opportunity.ranking_factors} /></div>
        <details className="mt-3 max-w-3xl">
          <summary className="flex w-fit cursor-pointer list-none items-center gap-2 text-[11px] font-medium text-muted-foreground hover:text-foreground"><Eye className="size-3.5" aria-hidden />Show evidence ({opportunity.evidence_refs.length})</summary>
          <ul className="mt-2 space-y-1 border-l border-border pl-3 font-mono text-[11px] text-muted-foreground">
            {opportunity.evidence_refs.map((reference) => <li key={reference} className="break-all">{reference}</li>)}
          </ul>
        </details>
      </div>
      <div className="col-start-2 flex items-center gap-2 lg:col-start-auto lg:block lg:pt-0.5">
        <span className="nd-label lg:hidden">Priority</span>
        <span className={`pc-num block text-[12px] leading-[18px] ${index < 3 ? "font-medium text-money" : "text-foreground"}`}>{opportunity.priority}</span>
      </div>
      <div className="col-start-2 lg:col-start-auto lg:pt-0.5">
        <span className={opportunity.requires_human ? "pc-pill pc-pill--warning" : "pc-pill pc-pill--positive"}>
          {opportunity.requires_human ? "Needs decision" : "Agent-ready"}
        </span>
      </div>
      <div className="col-start-2 flex flex-wrap gap-2 lg:col-start-auto lg:justify-end">
        <Button type="button" size="sm" disabled={busy} onClick={() => onAccept(opportunity)}>
          <Check className="size-3.5" aria-hidden />Create governed task
        </Button>
        <Button type="button" size="sm" variant="ghost" disabled={busy} onClick={() => onDismiss(opportunity)}>
          <X className="size-3.5" aria-hidden />Dismiss
        </Button>
      </div>
    </li>
  );
}

export default function OutcomeRadarPage() {
  const { apiBase, companyId } = useWorkspace();
  const queryClient = useQueryClient();
  const [actionError, setActionError] = useState<string | null>(null);
  const [completedTaskId, setCompletedTaskId] = useState<string | null>(null);

  const radar = useQuery({
    queryKey: ["hsm", "outcome-radar", apiBase, companyId],
    queryFn: async (): Promise<RadarResponse> => {
      const response = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/intelligence/outcome-radar?limit=12`), { cache: "no-store" });
      const raw: JsonValue = await response.json().catch(() => ({}));
      if (!response.ok) throw new Error(responseError(raw, `Outcome Radar unavailable (${response.status})`));
      if (!isRadarResponse(raw)) throw new Error("Outcome Radar returned an invalid response.");
      return raw;
    },
    enabled: Boolean(companyId),
    refetchInterval: 30_000,
  });

  const decision = useMutation({
    mutationFn: async ({ opportunity, action }: { opportunity: Opportunity; action: "accept" | "dismiss" }) => {
      const decisionResponse = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/intelligence/outcome-radar/${encodeURIComponent(opportunity.id)}/decision`), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ decision: action }),
      });
      const decisionRaw: JsonValue = await decisionResponse.json().catch(() => ({}));
      if (!decisionResponse.ok) {
        throw new Error(responseError(decisionRaw, `Radar decision failed (${decisionResponse.status})`));
      }
      const taskId = taskIdFromDecision(decisionRaw);
      if (action === "accept" && !taskId) throw new Error("Radar acceptance returned no task id.");
      return { taskId };
    },
    onSuccess: ({ taskId }) => {
      setActionError(null);
      setCompletedTaskId(taskId);
      void queryClient.invalidateQueries({ queryKey: ["hsm", "outcome-radar", apiBase, companyId] });
    },
    onError: (error) => {
      setActionError(error instanceof Error ? error.message : "Radar action failed.");
    },
  });

  const opportunities = radar.data?.opportunities ?? [];
  return (
    <div className="mx-auto w-full max-w-[1440px] space-y-[18px] pb-14">
      <header className="pt-1">
        <p className="pc-page-eyebrow">Decision queue</p>
        <h1 className="pc-page-title mt-2">What deserves attention next?</h1>
        <p className="pc-page-desc">Outcome Radar turns company signals into a short, explainable list of proposed moves. Review the evidence, then create ordinary governed work when the opportunity is real.</p>
      </header>

      {completedTaskId ? (
        <div className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-border bg-positive-soft px-4 py-3 text-[12px]" role="status">
          <span className="inline-flex items-center gap-2 font-medium text-positive"><Check className="size-4" aria-hidden />Governed task created and Radar decision recorded.</span>
          <Link href={`/workspace/issues?focus=${encodeURIComponent(completedTaskId)}`} className="inline-flex items-center gap-1 font-medium text-mint hover:underline">Open task <ArrowUpRight className="size-3.5" aria-hidden /></Link>
        </div>
      ) : null}
      {actionError ? <p className="rounded-lg border border-[color:var(--negative-line)] bg-negative-soft px-4 py-3 text-[12px] leading-5 text-negative" role="alert">{actionError}</p> : null}

      <section className="pc-panel pc-leaderboard overflow-hidden" aria-labelledby="radar-board-title">
        <div className="pc-card-head">
          <div className="min-w-0">
            <h2 id="radar-board-title" className="pc-card-title">Ranked next moves</h2>
            <p className="pc-card-meta mt-0.5 flex flex-wrap items-center gap-x-3 gap-y-1">
              <span className="font-mono tabular-nums">{radar.data?.summary.count ?? "—"} proposals</span>
              <span className="inline-flex items-center gap-1"><CircleAlert className="size-3 text-money" aria-hidden />Proposal-only · no external action</span>
              {radar.data?.generated_at ? <span>Updated {timeLabel(radar.data.generated_at)}</span> : null}
            </p>
          </div>
          <Button type="button" variant="ghost" size="sm" disabled={radar.isFetching} onClick={() => void radar.refetch()}>
            <RefreshCw className={`size-3.5 ${radar.isFetching ? "animate-spin" : ""}`} aria-hidden />Refresh
          </Button>
        </div>

        {opportunities.length > 0 ? (
          <div className={`pc-table-header hidden lg:grid ${RADAR_GRID}`} aria-hidden>
            <span>#</span>
            <span>Opportunity</span>
            <span className="text-right">Priority</span>
            <span>Status</span>
            <span className="text-right">Decision</span>
          </div>
        ) : null}

        {radar.isLoading ? <p className="px-4 py-10 text-[13px] text-muted-foreground">Reading company signals…</p> : null}
        {radar.error ? <p className="px-4 py-10 text-[13px] text-negative" role="alert">{radar.error instanceof Error ? radar.error.message : "Outcome Radar failed to load."}</p> : null}
        {!radar.isLoading && !radar.error && opportunities.length === 0 ? (
          <div className="px-4 py-10 text-center">
            <span className="pc-pill pc-pill--positive">Clear for now</span>
            <h3 className="mt-3 text-[14px] font-semibold text-foreground">No unresolved opportunities.</h3>
            <p className="mx-auto mt-1 max-w-xl text-[12px] leading-[18px] text-muted-foreground">New anomalies, quality warnings, intelligence signals, and unlinked goals will appear here when the company has something worth deciding.</p>
          </div>
        ) : null}
        <ol aria-label="Ranked company opportunities" className="[&>li:last-child]:border-b-0">
          {opportunities.map((opportunity, index) => (
            <OpportunityRow
              key={opportunity.id}
              opportunity={opportunity}
              index={index}
              busy={decision.isPending}
              onAccept={(item) => decision.mutate({ opportunity: item, action: "accept" })}
              onDismiss={(item) => decision.mutate({ opportunity: item, action: "dismiss" })}
            />
          ))}
        </ol>
      </section>
      <p className="text-[12px] leading-[18px] text-muted-foreground">Ranked by the five factors (impact, urgency, and confidence raise a move; effort and risk lower it), then by priority. Refreshes every 30 seconds; nothing here acts until you create a governed task.</p>
    </div>
  );
}
