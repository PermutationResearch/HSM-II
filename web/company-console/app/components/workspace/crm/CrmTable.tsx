"use client";

import { CalendarDays, MoreHorizontal } from "lucide-react";

import { Button } from "@/app/components/ui/button";
import { Checkbox } from "@/app/components/ui/checkbox";
import { Skeleton } from "@/app/components/ui/skeleton";
import {
  CRM_DEAL_STAGES,
  CRM_SPARK_WEEKS,
  crmAccountOwner,
  crmAccountStage,
  crmLastInteraction,
  crmStageLabel,
  crmStageProgress,
  crmWeeklyActivity,
  formatCrmMoney,
  isCrmDealStage,
  isOpenCrmDeal,
  type CrmAccount,
  type CrmDealRow,
  type CrmDealStage,
} from "@/app/lib/crm-model";

/** Tag tones: a tinted pill per stage and status, readable in light and dark themes. */
const STAGE_TONE = {
  lead: "border-slate-500/30 bg-slate-500/10 text-slate-700 dark:text-slate-300",
  in_discussion: "border-sky-500/30 bg-sky-500/10 text-sky-700 dark:text-sky-300",
  proposal_sent: "border-violet-500/30 bg-violet-500/10 text-violet-700 dark:text-violet-300",
  contract_sent: "border-amber-500/30 bg-amber-500/10 text-amber-700 dark:text-amber-300",
  contract_returned: "border-emerald-500/30 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300",
} satisfies Record<CrmDealStage, string>;

function statusTone(status: string): string {
  if (status === "active") return STAGE_TONE.contract_returned;
  if (status === "prospect") return STAGE_TONE.in_discussion;
  if (status === "churned") return "border-red-500/30 bg-red-500/10 text-red-700 dark:text-red-300";
  return NEUTRAL_TONE;
}

const NEUTRAL_TONE = "border-admin-border bg-muted/50 text-muted-foreground";

export function CrmTag({ children, tone = NEUTRAL_TONE }: { children: React.ReactNode; tone?: string }) {
  return <span className={`inline-flex h-5 shrink-0 items-center rounded-full border px-2 text-[11px] font-medium leading-none ${tone}`}>{children}</span>;
}

export function CrmStageTag({ stage }: { stage: string | null }) {
  return <CrmTag tone={isCrmDealStage(stage) ? STAGE_TONE[stage] : NEUTRAL_TONE}>{crmStageLabel(stage)}</CrmTag>;
}

export function CrmStatusTag({ status }: { status: string }) {
  return <CrmTag tone={statusTone(status)}>{status}</CrmTag>;
}

export function crmInitials(name: string): string {
  const words = name.trim().split(/\s+/).filter(Boolean);
  return (words.length > 1 ? `${words[0][0]}${words[1][0]}` : (words[0] ?? "?").slice(0, 2)).toUpperCase();
}

export function CrmMonogram({ name, size = "sm" }: { name: string; size?: "sm" | "lg" }) {
  return (
    <span
      aria-hidden
      className={`inline-flex shrink-0 items-center justify-center rounded-md border border-admin-border bg-muted font-semibold text-foreground/80 ${
        size === "lg" ? "size-12 text-base" : "size-6 text-[10px]"
      }`}
    >
      {crmInitials(name)}
    </span>
  );
}

export function formatCrmShortDate(value: string | null): string {
  if (!value) return "—";
  const at = new Date(value);
  if (Number.isNaN(at.getTime())) return "—";
  const options: Intl.DateTimeFormatOptions = { month: "short", day: "numeric" };
  if (at.getFullYear() !== new Date().getFullYear()) options.year = "numeric";
  return at.toLocaleDateString("en-US", options);
}

/** Weekly activity bars. Recent weeks render darker than older ones. */
export function CrmSparkline({ counts, tall = false }: { counts: number[]; tall?: boolean }) {
  const max = Math.max(1, ...counts);
  const total = counts.reduce((sum, count) => sum + count, 0);
  return (
    <span
      role="img"
      aria-label={`${total} linked record${total === 1 ? "" : "s"} over the last ${counts.length} weeks`}
      className={`inline-flex items-end gap-[2px] ${tall ? "h-10" : "h-3.5"}`}
    >
      {counts.map((count, index) => (
        <span
          // Bars are positional; the index is the week.
          key={index}
          className={`${tall ? "w-2" : "w-1"} rounded-[1px] ${
            count === 0 ? "bg-muted-foreground/15" : index >= counts.length - 4 ? "bg-emerald-500" : "bg-emerald-500/45"
          }`}
          style={{ height: `${count === 0 ? 14 : Math.max(30, (count / max) * 100)}%` }}
        />
      ))}
    </span>
  );
}

/** Segmented bar: one segment per stage, filled up to the furthest stage reached. */
export function CrmStageBar({ stage }: { stage: CrmDealStage | null }) {
  const progress = crmStageProgress(stage);
  if (!progress) return <span className="text-muted-foreground">—</span>;
  return (
    <span className="inline-flex items-center gap-2" title={`${crmStageLabel(stage)}: stage ${progress.step} of ${progress.of}`}>
      <span className="inline-flex gap-[2px]" aria-hidden>
        {CRM_DEAL_STAGES.map((candidate, index) => (
          <span key={candidate} className={`h-3 w-1.5 rounded-[1px] ${index < progress.step ? "bg-primary" : "bg-muted-foreground/20"}`} />
        ))}
      </span>
      <span className="w-[86px] truncate text-xs text-muted-foreground">{crmStageLabel(stage)}</span>
    </span>
  );
}

const HEAD = "sticky top-0 z-10 border-b border-admin-border bg-background px-3 py-2 text-left text-[11px] font-medium text-muted-foreground whitespace-nowrap";
const CELL = "border-b border-admin-border px-3 py-0 h-11 whitespace-nowrap align-middle";

function rowKeys(onOpen: () => void) {
  return (event: React.KeyboardEvent) => {
    if (event.target !== event.currentTarget) return;
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      onOpen();
    }
  };
}

export function CrmAccountsTable({
  accounts,
  loading,
  selected,
  activeId,
  onToggle,
  onToggleAll,
  onOpen,
  onOwner,
  empty,
}: {
  accounts: CrmAccount[];
  loading: boolean;
  selected: ReadonlySet<string>;
  activeId: string | null;
  onToggle: (id: string) => void;
  onToggleAll: () => void;
  onOpen: (id: string) => void;
  onOwner: (owner: string) => void;
  empty: string;
}) {
  const now = Date.now();
  const selectedHere = accounts.filter((account) => selected.has(account.customer.id)).length;
  const allState = selectedHere === 0 ? false : selectedHere === accounts.length ? true : "indeterminate";

  return (
    <div className="min-h-0 flex-1 overflow-auto" data-testid="crm-accounts-table-scroll">
      <table className="w-full min-w-[1080px] border-separate border-spacing-0 text-[13px]" data-testid="crm-accounts-table">
        <thead>
          <tr>
            <th scope="col" className={`${HEAD} w-10 pr-0`}>
              <Checkbox
                checked={allState}
                onCheckedChange={onToggleAll}
                aria-label={allState === true ? "Clear selection" : "Select all accounts in view"}
                disabled={accounts.length === 0}
              />
            </th>
            <th scope="col" className={HEAD}>Account</th>
            <th scope="col" className={HEAD}>Status &amp; stage</th>
            <th scope="col" className={HEAD}>Owner</th>
            <th scope="col" className={`${HEAD} text-right`}>Open deals</th>
            <th scope="col" className={`${HEAD} text-right`}>Pipeline</th>
            <th scope="col" className={HEAD}>Stage progress</th>
            <th scope="col" className={HEAD}>Activity, {CRM_SPARK_WEEKS} wk</th>
            <th scope="col" className={HEAD}>Last interaction</th>
            <th scope="col" className={`${HEAD} w-10`}>
              <span className="sr-only">Open</span>
            </th>
          </tr>
        </thead>
        <tbody>
          {loading
            ? Array.from({ length: 6 }, (_, index) => (
                <tr key={index}>
                  <td colSpan={10} className={CELL}>
                    <Skeleton className="h-5 w-full" />
                  </td>
                </tr>
              ))
            : accounts.map((account) => {
                const id = account.customer.id;
                const owner = crmAccountOwner(account);
                const stage = crmAccountStage(account);
                const interaction = crmLastInteraction(account);
                const isActive = activeId === id;
                const isSelected = selected.has(id);
                return (
                  <tr
                    key={id}
                    tabIndex={0}
                    aria-label={`Open ${account.customer.name}`}
                    aria-selected={isSelected}
                    onClick={() => onOpen(id)}
                    onKeyDown={rowKeys(() => onOpen(id))}
                    className={`cursor-pointer outline-none transition-colors hover:bg-muted/45 focus-visible:bg-muted/45 ${
                      isActive ? "bg-muted/70" : isSelected ? "bg-primary/[0.04]" : ""
                    }`}
                  >
                    <td className={`${CELL} w-10 pr-0`} onClick={(event) => event.stopPropagation()}>
                      <Checkbox checked={isSelected} onCheckedChange={() => onToggle(id)} aria-label={`Select ${account.customer.name}`} />
                    </td>
                    <td className={`${CELL} max-w-[260px]`}>
                      <span className="flex min-w-0 items-center gap-2.5">
                        <CrmMonogram name={account.customer.name} />
                        <span className="min-w-0">
                          <span className="block truncate font-medium text-foreground">{account.customer.name}</span>
                          {account.customer.organization || account.customer.email ? (
                            <span className="block truncate text-[11px] text-muted-foreground">
                              {account.customer.organization ?? account.customer.email}
                            </span>
                          ) : null}
                        </span>
                      </span>
                    </td>
                    <td className={CELL}>
                      <span className="flex items-center gap-1">
                        <CrmStatusTag status={account.customer.status} />
                        {account.customer.segment ? <CrmTag>{account.customer.segment}</CrmTag> : null}
                        {stage ? <CrmStageTag stage={stage} /> : null}
                      </span>
                    </td>
                    <td className={CELL} onClick={(event) => event.stopPropagation()}>
                      {owner ? (
                        <button
                          type="button"
                          onClick={() => onOwner(owner)}
                          className="inline-flex items-center gap-1.5 rounded-md px-1 py-0.5 hover:bg-muted"
                          title={`Show ${owner}'s accounts`}
                        >
                          <span className="inline-flex size-5 items-center justify-center rounded-full bg-muted text-[9px] font-semibold">
                            {crmInitials(owner)}
                          </span>
                          <span className="max-w-[120px] truncate">{owner}</span>
                        </button>
                      ) : (
                        <span className="text-muted-foreground">Unassigned</span>
                      )}
                    </td>
                    <td className={`${CELL} text-right tabular-nums`}>
                      {account.pipeline.open || <span className="text-muted-foreground">0</span>}
                      {account.pipeline.overdue ? <span className="ml-1 text-[11px] text-destructive">{account.pipeline.overdue} late</span> : null}
                    </td>
                    <td className={`${CELL} text-right font-medium tabular-nums`}>{formatCrmMoney(account.pipeline.openValueCents)}</td>
                    <td className={CELL}>
                      <CrmStageBar stage={stage} />
                    </td>
                    <td className={CELL}>
                      <CrmSparkline counts={crmWeeklyActivity(account.activity, now)} />
                    </td>
                    <td className={CELL}>
                      {interaction ? (
                        <span className="inline-flex items-center gap-1.5 text-muted-foreground">
                          <CalendarDays className="size-3.5" />
                          <span className="text-foreground">{formatCrmShortDate(interaction.at)}</span>
                          <span aria-hidden>·</span>
                          {interaction.label}
                        </span>
                      ) : (
                        <span className="text-muted-foreground">No history</span>
                      )}
                    </td>
                    <td className={`${CELL} w-10`}>
                      <Button variant="ghost" size="icon-xs" aria-label={`Open ${account.customer.name}`} tabIndex={-1}>
                        <MoreHorizontal className="size-4" />
                      </Button>
                    </td>
                  </tr>
                );
              })}
        </tbody>
      </table>
      {!loading && accounts.length === 0 ? (
        <p className="p-10 text-center text-sm text-muted-foreground" data-testid="crm-empty">
          {empty}
        </p>
      ) : null}
    </div>
  );
}

export function CrmDealsTable({
  rows,
  loading,
  onOpenAccount,
  empty,
}: {
  rows: CrmDealRow[];
  loading: boolean;
  onOpenAccount: (id: string) => void;
  empty: string;
}) {
  const now = Date.now();
  return (
    <div className="min-h-0 flex-1 overflow-auto">
      <table className="w-full min-w-[980px] border-separate border-spacing-0 text-[13px]" data-testid="crm-deals-table">
        <thead>
          <tr>
            <th scope="col" className={HEAD}>Deal</th>
            <th scope="col" className={HEAD}>Account</th>
            <th scope="col" className={HEAD}>Stage</th>
            <th scope="col" className={HEAD}>Owner</th>
            <th scope="col" className={`${HEAD} text-right`}>Value</th>
            <th scope="col" className={HEAD}>Due</th>
            <th scope="col" className={HEAD}>Next action</th>
            <th scope="col" className={HEAD}>Updated</th>
          </tr>
        </thead>
        <tbody>
          {loading
            ? Array.from({ length: 6 }, (_, index) => (
                <tr key={index}>
                  <td colSpan={8} className={CELL}>
                    <Skeleton className="h-5 w-full" />
                  </td>
                </tr>
              ))
            : rows.map(({ deal, accountId, accountName }) => {
                const open = isOpenCrmDeal(deal);
                const overdue = open && deal.dueAt !== null && Date.parse(deal.dueAt) < now;
                const openAccount = accountId ? () => onOpenAccount(accountId) : null;
                return (
                  <tr
                    key={deal.id}
                    tabIndex={openAccount ? 0 : -1}
                    onClick={openAccount ?? undefined}
                    onKeyDown={openAccount ? rowKeys(openAccount) : undefined}
                    className={`outline-none transition-colors ${openAccount ? "cursor-pointer hover:bg-muted/45 focus-visible:bg-muted/45" : ""} ${open ? "" : "text-muted-foreground"}`}
                  >
                    <td className={`${CELL} max-w-[280px]`}>
                      <span className="block truncate font-medium">{deal.title}</span>
                    </td>
                    <td className={CELL}>
                      {accountName ? (
                        <span className="inline-flex items-center gap-2">
                          <CrmMonogram name={accountName} />
                          <span className="max-w-[160px] truncate">{accountName}</span>
                        </span>
                      ) : (
                        <span className="text-muted-foreground" title="No account matches this deal's counterparty">
                          {deal.counterparty ?? "—"}
                        </span>
                      )}
                    </td>
                    <td className={CELL}>{open ? <CrmStageTag stage={deal.stage} /> : <CrmTag>{deal.status ?? "closed"}</CrmTag>}</td>
                    <td className={CELL}>{deal.owner ?? <span className="text-muted-foreground">Unassigned</span>}</td>
                    <td className={`${CELL} text-right tabular-nums`}>
                      {deal.amountCents !== null ? formatCrmMoney({ [deal.currency ?? "—"]: deal.amountCents }) : "—"}
                    </td>
                    <td className={`${CELL} ${overdue ? "text-destructive" : ""}`}>
                      {formatCrmShortDate(deal.dueAt)}
                      {overdue ? " · late" : ""}
                    </td>
                    <td className={`${CELL} max-w-[220px]`}>
                      <span className="block truncate text-muted-foreground">{deal.nextAction ?? "—"}</span>
                    </td>
                    <td className={`${CELL} text-muted-foreground`}>{formatCrmShortDate(deal.updatedAt)}</td>
                  </tr>
                );
              })}
        </tbody>
      </table>
      {!loading && rows.length === 0 ? <p className="p-10 text-center text-sm text-muted-foreground">{empty}</p> : null}
    </div>
  );
}
