"use client";

import Link from "next/link";
import { ScrollArea } from "@/app/components/ui/scroll-area";
import { Skeleton } from "@/app/components/ui/skeleton";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { hsmSpendRowToSpendSummary } from "@/app/lib/paperclip-hsm-bridge";
import { useCompanyAgents, useCompanySpendSummary } from "@/app/lib/hsm-queries";
import { formatCompactUsd } from "@/app/lib/utils";

const usd = new Intl.NumberFormat("en-US", { style: "currency", currency: "USD", maximumFractionDigits: 4 });

export default function WorkspaceCostsPage() {
  const { apiBase, companyId, companies } = useWorkspace();
  const company = companies.find((c) => c.id === companyId);
  const { data: spend, isLoading: spendLoading, error: spendError } = useCompanySpendSummary(apiBase, companyId);
  const { data: agents = [], isLoading: agentsLoading } = useCompanyAgents(apiBase, companyId);

  if (!companyId) {
    return <p className="pc-page-desc">Select a company in the header.</p>;
  }

  const budgetCents = agents
    .filter((a) => a.status !== "terminated" && a.budget_monthly_cents != null)
    .reduce((s, a) => s + Math.max(0, a.budget_monthly_cents ?? 0), 0);
  const budgetUsd = budgetCents / 100;
  const total = spend?.total_usd ?? 0;
  const last7d = spend?.last_7d_usd ?? null;
  const projected = spend?.projected_monthly_usd ?? null;
  const costPerTask = spend?.cost_per_task_usd ?? null;
  const utilPct = budgetUsd > 0 ? Math.min(100, Math.round((total / budgetUsd) * 100)) : null;
  // Leaderboard order: largest category first. Presentation only; the data is unchanged.
  const byKind = [...(spend?.by_kind ?? [])].sort((left, right) => right.amount_usd - left.amount_usd);
  const byKindTotal = byKind.reduce((sum, row) => sum + Math.max(0, row.amount_usd), 0);
  const kpiStats = [
    { label: "Last 7 days", value: last7d },
    { label: "Projected monthly", value: projected },
    { label: "Per task with spend", value: costPerTask != null && costPerTask > 0 ? costPerTask : null },
  ];

  return (
    <div className="mx-auto w-full max-w-[1440px] space-y-[18px] pb-14">
      <div>
        <p className="pc-page-eyebrow">Finance</p>
        <h1 className="pc-page-title mt-2">Costs</h1>
        <p className="pc-page-desc">
          Spending summary{company ? (
            <>
              {" "}for <span className="text-foreground">{company.display_name}</span>
            </>
          ) : null}. Compare with agent budgets on{" "}
          <Link href="/workspace/agents" className="text-primary underline-offset-4 hover:underline">
            Agents
          </Link>.
        </p>
      </div>

      {spendError ? (
        <div className="rounded-lg border border-[color:var(--negative-line)] bg-negative-soft px-4 py-3 text-[12px] text-negative" role="alert">
          {spendError instanceof Error ? spendError.message : String(spendError)}
        </div>
      ) : null}

      <div className="grid gap-[18px] lg:grid-cols-[minmax(0,1.6fr)_minmax(0,1fr)]">
        <section className="pc-panel overflow-hidden" aria-labelledby="costs-month-title">
          <div className="pc-card-head">
            <h2 id="costs-month-title" className="pc-card-title">Month spend (recorded)</h2>
            <span className="pc-card-meta">USD</span>
          </div>
          <div className="flex flex-wrap items-end justify-between gap-x-[30px] gap-y-4 px-4 py-4">
            <div className="min-w-0">
              {spendLoading ? (
                <Skeleton className="h-8 w-40" />
              ) : (
                <p className="pc-kpi">{usd.format(total)}</p>
              )}
              {utilPct != null && !agentsLoading ? (
                <p className="mt-1 text-[12px] leading-[18px] text-muted-foreground">
                  ~<span className="font-mono tabular-nums">{utilPct}%</span> of <span className="font-mono tabular-nums">{usd.format(budgetUsd)}</span> combined monthly agent budgets (if set).
                </p>
              ) : !agentsLoading && budgetUsd <= 0 ? (
                <p className="mt-1 text-[12px] leading-[18px] text-muted-foreground">No monthly budgets on agents — set budgets to see utilization.</p>
              ) : null}
            </div>
            <dl className="flex flex-wrap gap-x-[30px] gap-y-3">
              {kpiStats.map((stat) => (
                <div key={stat.label} className="text-right">
                  <dt className="nd-label">{stat.label}</dt>
                  <dd className="pc-stat mt-1 text-[16px] leading-6" title={stat.value != null ? usd.format(stat.value) : undefined}>
                    {spendLoading ? "…" : stat.value != null ? formatCompactUsd(stat.value) : "—"}
                  </dd>
                </div>
              ))}
            </dl>
          </div>
        </section>

        <section className="pc-panel overflow-hidden" aria-labelledby="costs-raw-title">
          <div className="pc-card-head">
            <h2 id="costs-raw-title" className="pc-card-title">Raw data</h2>
            <span className="pc-card-meta">Machine-readable format for charts and exports</span>
          </div>
          <div className="px-4 py-4 font-mono text-[11px] text-muted-foreground">
            {spend ? (
              <pre className="max-h-40 overflow-auto rounded-md border border-border bg-surface-sunk p-2 text-[11px]">
                {JSON.stringify(hsmSpendRowToSpendSummary(spend), null, 2)}
              </pre>
            ) : spendLoading ? (
              <Skeleton className="h-24 w-full" />
            ) : (
              "—"
            )}
          </div>
        </section>
      </div>

      <section className="pc-panel pc-leaderboard overflow-hidden" aria-labelledby="costs-kind-title">
        <div className="pc-card-head">
          <h2 id="costs-kind-title" className="pc-card-title">By category</h2>
          <span className="pc-card-meta">Spending broken down by type, largest first</span>
        </div>
        <ScrollArea className="h-[min(50vh,400px)]">
          <div className="min-w-[480px]" role="table" aria-label="Spend by category">
            <div className="pc-table-header sticky top-0 z-[1] grid-cols-[48px_minmax(0,1fr)_96px_120px]" role="row">
              <span role="columnheader">#</span>
              <span role="columnheader">Kind</span>
              <span role="columnheader" className="text-right">Share</span>
              <span role="columnheader" className="text-right">Amount</span>
            </div>
            {spendLoading
              ? Array.from({ length: 5 }).map((_, i) => (
                  <div key={i} className="flex gap-2 border-b border-[color:var(--border-soft)] px-[14px] py-[15px]" aria-hidden>
                    <Skeleton className="h-4 flex-1" />
                    <Skeleton className="h-4 w-24" />
                  </div>
                ))
              : byKind.length === 0
                ? (
                    <div role="row">
                      <p role="cell" className="px-4 py-10 text-center text-[12px] text-muted-foreground">No spend events yet for this company.</p>
                    </div>
                  )
                : byKind.map((row, index) => {
                    const top = index < 3;
                    const share = byKindTotal > 0 ? (Math.max(0, row.amount_usd) / byKindTotal) * 100 : null;
                    return (
                      <div
                        key={row.kind}
                        className="pc-table-row grid grid-cols-[48px_minmax(0,1fr)_96px_120px] items-center gap-2"
                        role="row"
                      >
                        <span role="cell" className={top ? "pc-rank pc-rank--top" : "pc-rank"}>{index + 1}</span>
                        <span role="cell" className="truncate font-mono text-[12px] text-foreground">{row.kind}</span>
                        <span role="cell" className="pc-num text-muted-foreground">{share != null ? `${share.toFixed(1)}%` : "—"}</span>
                        <span
                          role="cell"
                          className={top ? "pc-num font-medium text-money" : "pc-num text-foreground"}
                          title={usd.format(row.amount_usd)}
                        >
                          {formatCompactUsd(row.amount_usd)}
                        </span>
                      </div>
                    );
                  })}
          </div>
        </ScrollArea>
      </section>
      <p className="text-[12px] leading-[18px] text-muted-foreground">
        Recorded spend events for this company. Compact amounts round to cents ($23.11K); hover an amount for the exact value. Share is of the categories listed.
      </p>
    </div>
  );
}
