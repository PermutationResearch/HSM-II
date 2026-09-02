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
  if (value >= 0.8) return "text-amber-700";
  if (value >= 0.55) return "text-[color:var(--apple-secondary-label)]";
  return "text-[color:var(--apple-tertiary-label)]";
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
    <dl className="grid grid-cols-2 gap-x-5 gap-y-2 sm:grid-cols-5">
      {rows.map(([label, value]) => (
        <div key={label}>
          <dt className="text-[10px] uppercase tracking-[0.08em] text-[color:var(--apple-tertiary-label)]">{label}</dt>
          <dd className={`mt-0.5 text-[12px] font-medium ${factorTone(value)}`}>{factorLabel(value)}</dd>
        </div>
      ))}
    </dl>
  );
}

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
    <li className="border-b border-[color:var(--apple-separator)] py-6 first:border-t first:border-[color:var(--apple-separator)]">
      <div className="grid gap-5 lg:grid-cols-[44px_minmax(0,1fr)_auto] lg:items-start">
        <div className="flex size-8 items-center justify-center rounded-full bg-[color:var(--apple-fill-secondary)] font-mono text-[12px] text-[color:var(--apple-secondary-label)]">
          {String(index + 1).padStart(2, "0")}
        </div>
        <div className="min-w-0">
          <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
            <span className="text-[10px] font-semibold uppercase tracking-[0.1em] text-primary">{kindLabel(opportunity.kind)}</span>
            <span className="text-[10px] text-[color:var(--apple-tertiary-label)]">{opportunity.source.replaceAll("_", " ")}</span>
            <span className="inline-flex items-center gap-1 text-[10px] text-[color:var(--apple-tertiary-label)]"><Clock3 className="size-3" />{timeLabel(opportunity.created_at)}</span>
          </div>
          <h2 className="mt-2 max-w-3xl text-[18px] font-semibold tracking-[-0.02em] text-[color:var(--apple-label)]">{opportunity.title}</h2>
          <p className="mt-2 max-w-3xl text-[13px] leading-6 text-[color:var(--apple-secondary-label)]">{opportunity.summary}</p>
          <p className="mt-3 text-[12px] font-medium text-[color:var(--apple-label)]">Next: <span className="font-normal text-[color:var(--apple-secondary-label)]">{opportunity.next_action}</span></p>
          <div className="mt-5"><RadarFactors factors={opportunity.ranking_factors} /></div>
          <details className="mt-5 max-w-3xl">
            <summary className="flex cursor-pointer list-none items-center gap-2 text-[11px] font-medium text-[color:var(--apple-secondary-label)] hover:text-[color:var(--apple-label)]"><Eye className="size-3.5" />Show evidence ({opportunity.evidence_refs.length})</summary>
            <ul className="mt-3 space-y-1 border-l border-[color:var(--apple-separator-strong)] pl-3 font-mono text-[10px] text-[color:var(--apple-tertiary-label)]">
              {opportunity.evidence_refs.map((reference) => <li key={reference} className="break-all">{reference}</li>)}
            </ul>
          </details>
        </div>
        <div className="flex flex-wrap gap-2 lg:max-w-[190px] lg:justify-end">
          <Button type="button" size="sm" className="h-8 text-[11px]" disabled={busy} onClick={() => onAccept(opportunity)}>
            <Check className="mr-1.5 size-3.5" />Create governed task
          </Button>
          <Button type="button" size="sm" variant="ghost" className="h-8 text-[11px] text-[color:var(--apple-secondary-label)]" disabled={busy} onClick={() => onDismiss(opportunity)}>
            <X className="mr-1.5 size-3.5" />Dismiss
          </Button>
        </div>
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
    <div className="mx-auto w-full max-w-[1120px] pb-14">
      <header className="border-b border-[color:var(--apple-separator)] pb-7 pt-1">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <p className="text-[11px] font-semibold uppercase tracking-[0.14em] text-primary">Decision queue</p>
          <Button type="button" variant="ghost" size="sm" className="h-8 text-[11px]" disabled={radar.isFetching} onClick={() => void radar.refetch()}>
            <RefreshCw className={`mr-1.5 size-3.5 ${radar.isFetching ? "animate-spin" : ""}`} />Refresh
          </Button>
        </div>
        <h1 className="mt-3 text-[32px] font-semibold tracking-[-0.04em] text-[color:var(--apple-label)] sm:text-[40px]">What deserves attention next?</h1>
        <p className="mt-3 max-w-2xl text-[13px] leading-6 text-[color:var(--apple-secondary-label)]">Outcome Radar turns company signals into a short, explainable list of proposed moves. Review the evidence, then create ordinary governed work when the opportunity is real.</p>
        <div className="mt-5 flex flex-wrap items-center gap-x-5 gap-y-2 text-[11px] text-[color:var(--apple-tertiary-label)]">
          <span>{radar.data?.summary.count ?? "—"} proposals</span>
          <span className="inline-flex items-center gap-1.5"><CircleAlert className="size-3.5 text-amber-600" />Proposal-only · no external action</span>
          {radar.data?.generated_at ? <span>Updated {timeLabel(radar.data.generated_at)}</span> : null}
        </div>
      </header>

      {completedTaskId ? (
        <div className="flex flex-wrap items-center justify-between gap-3 border-b border-[color:var(--apple-separator)] py-4 text-[12px]" role="status">
          <span className="inline-flex items-center gap-2 text-emerald-700"><Check className="size-4" />Governed task created and Radar decision recorded.</span>
          <Link href={`/workspace/issues?focus=${encodeURIComponent(completedTaskId)}`} className="inline-flex items-center gap-1 font-medium text-primary hover:underline">Open task <ArrowUpRight className="size-3.5" /></Link>
        </div>
      ) : null}
      {actionError ? <p className="border-b border-red-200 bg-red-50 px-3 py-3 text-[12px] leading-5 text-red-700" role="alert">{actionError}</p> : null}
      {radar.isLoading ? <p className="py-10 text-[13px] text-[color:var(--apple-secondary-label)]">Reading company signals…</p> : null}
      {radar.error ? <p className="py-10 text-[13px] text-red-700" role="alert">{radar.error instanceof Error ? radar.error.message : "Outcome Radar failed to load."}</p> : null}
      {!radar.isLoading && !radar.error && opportunities.length === 0 ? (
        <section className="border-b border-[color:var(--apple-separator)] py-14">
          <p className="text-[11px] font-semibold uppercase tracking-[0.12em] text-emerald-700">Clear for now</p>
          <h2 className="mt-2 text-[22px] font-semibold tracking-[-0.03em] text-[color:var(--apple-label)]">No unresolved opportunities.</h2>
          <p className="mt-2 max-w-xl text-[13px] leading-6 text-[color:var(--apple-secondary-label)]">New anomalies, quality warnings, intelligence signals, and unlinked goals will appear here when the company has something worth deciding.</p>
        </section>
      ) : null}
      <ol aria-label="Ranked company opportunities">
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
    </div>
  );
}
