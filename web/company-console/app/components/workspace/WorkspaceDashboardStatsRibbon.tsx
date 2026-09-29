"use client";

import type { HsmCompanyOpsOverview, HsmSelfImprovementSummary } from "@/app/lib/hsm-api-types";
import { cn } from "@/app/lib/utils";

type Props = {
  opsOverview: HsmCompanyOpsOverview | undefined;
  selfImprove: HsmSelfImprovementSummary | undefined;
};

/**
 * Single dashboard ribbon — merges ops overview + learning strips into one card.
 */
export function WorkspaceDashboardStatsRibbon({ opsOverview, selfImprove }: Props) {
  if (!opsOverview && !selfImprove) return null;

  const primaryStats = opsOverview
    ? [
        {
          label: "Agents",
          value: String(opsOverview.overview.agents_total),
          tone: "text-foreground",
        },
        {
          label: "Open tasks",
          value: String(opsOverview.overview.tasks_open),
          tone: "text-foreground",
        },
        {
          label: "Need you",
          value: String(opsOverview.overview.tasks_requires_human),
          tone: opsOverview.overview.tasks_requires_human > 0 ? "text-amber-400" : "text-foreground",
        },
        {
          label: "Spend",
          value: `$${opsOverview.overview.spend_total_usd.toFixed(2)}`,
          tone: "text-foreground",
        },
      ]
    : [];

  return (
    <div className="mb-4 overflow-hidden rounded-xl border border-admin-border bg-card">
      {opsOverview ? (
        <div
          className={cn(
            "grid gap-2 px-4 py-3 sm:grid-cols-2 xl:grid-cols-4",
            selfImprove && "border-b border-border/60",
          )}
        >
          {primaryStats.map((stat) => (
            <div key={stat.label} className="rounded-lg border border-admin-border bg-black/10 px-3 py-2.5">
              <p className="font-mono text-[10px] uppercase tracking-[0.08em] text-muted-foreground">{stat.label}</p>
              <p className={cn("mt-1 text-lg font-medium tracking-tight", stat.tone)}>{stat.value}</p>
            </div>
          ))}
        </div>
      ) : null}
      {selfImprove ? (
        <div className="flex flex-wrap items-center gap-x-4 gap-y-1 px-4 py-2.5 text-sm text-muted-foreground">
          <span className="font-medium text-foreground">Fixes applied (7d)</span>
          <span>{Math.round(selfImprove.first_pass_success_rate_7d * 100)}% first-pass</span>
          <span>{selfImprove.proposals_applied_7d} improvements applied</span>
          {selfImprove.total_failures_7d > 0 ? <span>{selfImprove.total_failures_7d} failures analyzed</span> : null}
          {opsOverview?.roi ? (
            <span className="hidden h-4 w-px bg-border sm:block" aria-hidden />
          ) : null}
          {opsOverview?.roi ? <span>{opsOverview.roi.avg_cycle_time_hours_30d.toFixed(1)}h avg cycle</span> : null}
          {opsOverview?.universality?.cost_per_resolved_operation != null ? (
            <span>${opsOverview.universality.cost_per_resolved_operation.toFixed(2)} /task</span>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
