"use client";

import { useState } from "react";
import { AlertTriangle, Building2, FileText, Loader2, Mail, MessageSquare, ShoppingBag } from "lucide-react";

import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/app/components/ui/dialog";
import { Input } from "@/app/components/ui/input";
import { Label } from "@/app/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/app/components/ui/select";
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from "@/app/components/ui/sheet";
import {
  CrmMonogram,
  CrmSparkline,
  CrmStageTag,
  CrmStatusTag,
  CrmTag,
  formatCrmShortDate,
} from "@/app/components/workspace/crm/CrmTable";
import {
  CRM_ACTIVITY_KIND_LABELS,
  CRM_DEAL_STAGES,
  CRM_HEALTH_LABELS,
  CRM_SPARK_WEEKS,
  CRM_STAGE_LABELS,
  CRM_STATUSES,
  buildCrmNewAccountPayload,
  crmAccountOwner,
  crmActivityBreakdown,
  crmOpenStageCounts,
  crmWeeklyActivity,
  findCrmDuplicates,
  formatCrmMoney,
  isOpenCrmDeal,
  type CrmAccount,
  type CrmHealthLevel,
  type CrmNewAccountForm,
  type CrmNewAccountPayload,
} from "@/app/lib/crm-model";

export function crmHealthVariant(level: CrmHealthLevel): "default" | "secondary" | "destructive" | "outline" {
  if (level === "at_risk") return "destructive";
  if (level === "engaged") return "default";
  if (level === "quiet") return "secondary";
  return "outline";
}

export function formatCrmDate(value: string | null): string {
  if (!value) return "—";
  const at = new Date(value);
  return Number.isNaN(at.getTime()) ? "—" : at.toLocaleDateString("en-US", { month: "short", day: "numeric", year: "numeric" });
}

const ACTIVITY_WINDOWS = [7, 30, 90] as const;

function SectionTitle({ id, children, aside }: { id: string; children: React.ReactNode; aside?: React.ReactNode }) {
  return (
    <div className="flex items-center justify-between gap-2">
      <h3 id={id} className="text-sm font-semibold">
        {children}
      </h3>
      {aside}
    </div>
  );
}

function Field({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="min-w-0">
      <dt className="text-[11px] text-muted-foreground">{label}</dt>
      <dd className="mt-0.5 truncate text-[13px]">{children}</dd>
    </div>
  );
}

function Tile({ icon, label, value }: { icon: React.ReactNode; label: string; value: number }) {
  return (
    <div className="rounded-lg border border-admin-border bg-muted/30 px-3 py-2.5">
      <p className="flex items-center gap-1.5 text-[11px] text-muted-foreground">
        {icon}
        {label}
      </p>
      <p className="mt-1 text-lg font-semibold tabular-nums">{value}</p>
    </div>
  );
}

/** One row per stage: a segment per open deal at that stage. */
function StageRows({ account }: { account: CrmAccount }) {
  const { byStage, unstaged } = crmOpenStageCounts(account.deals);
  const max = Math.max(1, unstaged, ...Object.values(byStage));
  const rows: Array<{ key: string; label: string; count: number }> = [
    ...CRM_DEAL_STAGES.map((stage) => ({ key: stage, label: CRM_STAGE_LABELS[stage], count: byStage[stage] })),
    ...(unstaged ? [{ key: "unstaged", label: "No stage", count: unstaged }] : []),
  ];
  return (
    <ul className="space-y-1.5">
      {rows.map((row) => (
        <li key={row.key} className="grid grid-cols-[112px_1fr_24px] items-center gap-3 text-xs">
          <span className="truncate text-muted-foreground">{row.label}</span>
          <span className="flex h-2.5 gap-[2px]" aria-hidden>
            {Array.from({ length: max }, (_, index) => (
              <span key={index} className={`flex-1 rounded-[1px] ${index < row.count ? "bg-primary" : "bg-muted-foreground/15"}`} />
            ))}
          </span>
          <span className="text-right tabular-nums">{row.count}</span>
        </li>
      ))}
    </ul>
  );
}

function AccountDetail({ account }: { account: CrmAccount }) {
  const [windowDays, setWindowDays] = useState<(typeof ACTIVITY_WINDOWS)[number]>(30);
  const now = Date.now();
  const owner = crmAccountOwner(account);
  const breakdown = crmActivityBreakdown(account.activity, now, windowDays);
  const { customer, pipeline } = account;

  return (
    <div className="space-y-6 px-5 pb-6">
      <div className="flex items-start gap-3">
        <CrmMonogram name={customer.name} size="lg" />
        <div className="min-w-0 space-y-1.5">
          <SheetTitle className="truncate text-lg">{customer.name}</SheetTitle>
          <div className="flex flex-wrap gap-1">
            <CrmStatusTag status={customer.status} />
            {customer.segment ? <CrmTag>{customer.segment}</CrmTag> : null}
            <Badge variant={crmHealthVariant(account.health.level)} className="h-5 rounded-full px-2 text-[11px]">
              {CRM_HEALTH_LABELS[account.health.level]}
            </Badge>
          </div>
        </div>
      </div>

      <section aria-labelledby="crm-summary-heading" className="space-y-2">
        <SectionTitle id="crm-summary-heading">Account summary</SectionTitle>
        <dl className="grid grid-cols-2 gap-x-4 gap-y-3 rounded-lg border border-admin-border p-3">
          <Field label="Owner">{owner ?? <span className="text-muted-foreground">Unassigned</span>}</Field>
          <Field label="Email">
            {customer.email ? (
              <a href={`mailto:${customer.email}`} className="underline-offset-2 hover:underline">
                {customer.email}
              </a>
            ) : (
              <span className="text-muted-foreground">—</span>
            )}
          </Field>
          <Field label="Organization">{customer.organization ?? <span className="text-muted-foreground">—</span>}</Field>
          <Field label="Customer since">{formatCrmDate(customer.createdAt)}</Field>
        </dl>
      </section>

      <section aria-labelledby="crm-pipeline-heading" className="space-y-3">
        <SectionTitle id="crm-pipeline-heading">Pipeline</SectionTitle>
        <div>
          <p className="text-[28px] font-semibold leading-none tabular-nums">{formatCrmMoney(pipeline.openValueCents)}</p>
          <p className="mt-1.5 text-xs text-muted-foreground">
            {pipeline.open} open
            {pipeline.overdue ? <span className="text-destructive"> · {pipeline.overdue} past due</span> : null} · {pipeline.won} won · {pipeline.lost} lost
          </p>
        </div>
        <StageRows account={account} />
        {account.deals.length ? (
          <ul className="divide-y divide-admin-border rounded-lg border border-admin-border text-[13px]">
            {account.deals.map((deal) => {
              const open = isOpenCrmDeal(deal);
              const overdue = open && deal.dueAt !== null && Date.parse(deal.dueAt) < now;
              return (
                <li key={deal.id} className="flex items-center justify-between gap-3 px-3 py-2">
                  <div className="min-w-0">
                    <p className="truncate font-medium">{deal.title}</p>
                    <p className="truncate text-xs text-muted-foreground">
                      {[deal.owner, deal.nextAction ? `Next: ${deal.nextAction}` : null, deal.dueAt ? `due ${formatCrmShortDate(deal.dueAt)}` : null]
                        .filter(Boolean)
                        .join(" · ") || "No next action"}
                    </p>
                  </div>
                  <div className="flex shrink-0 items-center gap-2">
                    {deal.amountCents !== null ? (
                      <span className="tabular-nums text-muted-foreground">{formatCrmMoney({ [deal.currency ?? "—"]: deal.amountCents })}</span>
                    ) : null}
                    {overdue ? (
                      <CrmTag tone="border-red-500/30 bg-red-500/10 text-red-700 dark:text-red-300">past due</CrmTag>
                    ) : open ? (
                      <CrmStageTag stage={deal.stage} />
                    ) : (
                      <CrmTag>{deal.status ?? "closed"}</CrmTag>
                    )}
                  </div>
                </li>
              );
            })}
          </ul>
        ) : (
          <p className="text-sm text-muted-foreground">No deals name this account as counterparty.</p>
        )}
      </section>

      <section aria-labelledby="crm-activity-heading" className="space-y-3">
        <SectionTitle
          id="crm-activity-heading"
          aside={
            <div role="tablist" aria-label="Activity window" className="flex rounded-md border border-admin-border p-0.5">
              {ACTIVITY_WINDOWS.map((days) => (
                <button
                  key={days}
                  type="button"
                  role="tab"
                  aria-selected={windowDays === days}
                  onClick={() => setWindowDays(days)}
                  className={`rounded px-2 py-0.5 text-[11px] ${windowDays === days ? "bg-muted font-medium text-foreground" : "text-muted-foreground"}`}
                >
                  {days}d
                </button>
              ))}
            </div>
          }
        >
          Activity
        </SectionTitle>
        <div className="flex items-end justify-between gap-4">
          <div>
            <p className="text-2xl font-semibold leading-none tabular-nums">{breakdown.total}</p>
            <p className="mt-1 text-xs text-muted-foreground">linked records, last {windowDays} days</p>
          </div>
          <CrmSparkline counts={crmWeeklyActivity(account.activity, now)} tall />
        </div>
        <div className="grid grid-cols-2 gap-2">
          <Tile icon={<Mail className="size-3.5" />} label="Emails" value={breakdown.byKind.email} />
          <Tile icon={<ShoppingBag className="size-3.5" />} label="Orders" value={breakdown.byKind.order} />
          <Tile icon={<FileText className="size-3.5" />} label="Invoices" value={breakdown.byKind.invoice} />
          <Tile icon={<MessageSquare className="size-3.5" />} label="Tickets & requests" value={breakdown.byKind.ticket + breakdown.byKind.request} />
        </div>
        {account.activity.length ? (
          <ul className="divide-y divide-admin-border rounded-lg border border-admin-border text-[13px]">
            {account.activity.slice(0, 10).map((item) => (
              <li key={item.id} className="flex items-center justify-between gap-3 px-3 py-2">
                <span className="flex min-w-0 items-center gap-2">
                  <CrmTag>{CRM_ACTIVITY_KIND_LABELS[item.kind]}</CrmTag>
                  <span className="truncate">{item.label}</span>
                </span>
                <span className="shrink-0 text-xs text-muted-foreground">{formatCrmShortDate(item.at)}</span>
              </li>
            ))}
          </ul>
        ) : (
          <p className="text-sm text-muted-foreground">No emails, orders, invoices, tickets, or requests linked to this account.</p>
        )}
        <p className="text-[11px] text-muted-foreground">Bars: linked records per week, last {CRM_SPARK_WEEKS} weeks.</p>
      </section>

      <section aria-labelledby="crm-health-heading" className="space-y-2">
        <SectionTitle id="crm-health-heading">Why it is {CRM_HEALTH_LABELS[account.health.level].toLowerCase()}</SectionTitle>
        <ul className="list-disc space-y-0.5 pl-5 text-sm text-muted-foreground">
          {account.health.reasons.map((reason) => (
            <li key={reason}>{reason}</li>
          ))}
        </ul>
      </section>

      <p className="font-mono text-[10px] text-muted-foreground">
        customer {customer.id} · updated {formatCrmDate(customer.updatedAt)}
      </p>
    </div>
  );
}

export function CrmAccountSheet({ account, onOpenChange }: { account: CrmAccount | null; onOpenChange: (open: boolean) => void }) {
  return (
    <Sheet open={!!account} onOpenChange={onOpenChange}>
      <SheetContent className="w-full gap-0 overflow-y-auto p-0 sm:max-w-[560px]" data-testid="crm-account-sheet">
        <SheetHeader className="border-b border-admin-border px-5 py-3">
          <p className="flex items-center gap-2 text-[13px] font-medium">
            <Building2 className="size-4 text-muted-foreground" />
            Account detail
          </p>
          <SheetDescription className="sr-only">Pipeline, activity, and health for this account.</SheetDescription>
        </SheetHeader>
        {account ? (
          <div className="pt-5">
            {/* Keyed so the activity window resets per account. */}
            <AccountDetail key={account.customer.id} account={account} />
          </div>
        ) : null}
      </SheetContent>
    </Sheet>
  );
}

const EMPTY_FORM: CrmNewAccountForm = { name: "", email: "", organization: "", segment: "", status: "prospect" };

export function CrmNewAccountDialog({
  open,
  onOpenChange,
  accounts,
  onCreate,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  accounts: CrmAccount[];
  onCreate: (payload: CrmNewAccountPayload) => Promise<void>;
}) {
  const [form, setForm] = useState<CrmNewAccountForm>(EMPTY_FORM);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const duplicates = findCrmDuplicates(accounts, form);

  const update = (field: keyof CrmNewAccountForm) => (value: string) => setForm((current) => ({ ...current, [field]: value }));

  const close = (next: boolean) => {
    if (!next) {
      setForm(EMPTY_FORM);
      setError(null);
    }
    onOpenChange(next);
  };

  const submit = async () => {
    const validation = buildCrmNewAccountPayload(form);
    if (!validation.ok) {
      setError(validation.message);
      return;
    }
    setSaving(true);
    setError(null);
    try {
      await onCreate(validation.payload);
      close(false);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "The account could not be created.");
    } finally {
      setSaving(false);
    }
  };

  return (
    <Dialog open={open} onOpenChange={close}>
      <DialogContent className="sm:max-w-md" data-testid="crm-new-account-dialog">
        <DialogHeader>
          <DialogTitle>New account</DialogTitle>
          <DialogDescription>
            Saved through the governed customers route. Company OS checks your authority and records a receipt.
          </DialogDescription>
        </DialogHeader>
        <form
          className="space-y-3"
          onSubmit={(event) => {
            event.preventDefault();
            void submit();
          }}
        >
          <div className="space-y-1">
            <Label htmlFor="crm-new-name">Name</Label>
            <Input id="crm-new-name" value={form.name} onChange={(e) => update("name")(e.target.value)} required autoFocus />
          </div>
          <div className="grid gap-3 sm:grid-cols-2">
            <div className="space-y-1">
              <Label htmlFor="crm-new-org">Organization</Label>
              <Input id="crm-new-org" value={form.organization} onChange={(e) => update("organization")(e.target.value)} />
            </div>
            <div className="space-y-1">
              <Label htmlFor="crm-new-email">Email</Label>
              <Input id="crm-new-email" type="email" value={form.email} onChange={(e) => update("email")(e.target.value)} />
            </div>
            <div className="space-y-1">
              <Label htmlFor="crm-new-segment">Segment</Label>
              <Input id="crm-new-segment" value={form.segment} onChange={(e) => update("segment")(e.target.value)} placeholder="e.g. smb" />
            </div>
            <div className="space-y-1">
              <Label htmlFor="crm-new-status">Status</Label>
              <Select value={form.status} onValueChange={update("status")}>
                <SelectTrigger id="crm-new-status">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {CRM_STATUSES.map((status) => (
                    <SelectItem key={status} value={status}>
                      {status}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
          </div>
          {duplicates.length ? (
            <p className="flex items-start gap-2 rounded-md border border-admin-border bg-background/55 p-2 text-xs text-muted-foreground" role="status">
              <AlertTriangle className="mt-0.5 size-3.5 shrink-0" />
              Possible duplicate of {duplicates.map((customer) => customer.name).join(", ")}.
            </p>
          ) : null}
          {error ? (
            <p className="text-sm text-destructive" role="alert">
              {error}
            </p>
          ) : null}
          <DialogFooter>
            <Button type="button" variant="outline" onClick={() => close(false)}>
              Cancel
            </Button>
            <Button type="submit" disabled={saving} data-testid="crm-new-account-submit">
              {saving ? <Loader2 className="size-4 animate-spin" /> : null}
              Create account
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
