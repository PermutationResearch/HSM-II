"use client";

import { useState } from "react";
import { AlertTriangle, Loader2 } from "lucide-react";

import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/app/components/ui/dialog";
import { Input } from "@/app/components/ui/input";
import { Label } from "@/app/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/app/components/ui/select";
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from "@/app/components/ui/sheet";
import {
  CRM_HEALTH_LABELS,
  CRM_STATUSES,
  CRM_TREND_MONTHS,
  buildCrmNewAccountPayload,
  crmStageLabel,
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

function trendMonthLabels(now: Date): string[] {
  return Array.from({ length: CRM_TREND_MONTHS }, (_, index) => {
    const month = new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth() - (CRM_TREND_MONTHS - 1 - index), 1));
    return month.toLocaleDateString("en-US", { month: "short", timeZone: "UTC" });
  });
}

export function CrmTrendBars({ trend, compact = false }: { trend: number[]; compact?: boolean }) {
  const max = Math.max(1, ...trend);
  const labels = trendMonthLabels(new Date());
  const summary = trend.map((count, index) => `${labels[index]} ${count}`).join(", ");
  return (
    <div role="img" aria-label={`Activity per month: ${summary}`} className={compact ? "flex h-5 items-end gap-0.5" : "space-y-1"}>
      <div className={compact ? "contents" : "flex h-16 items-end gap-1.5"}>
        {trend.map((count, index) => (
          <span
            key={labels[index]}
            className={`${compact ? "w-1.5" : "flex-1"} rounded-sm ${count ? "bg-foreground/70" : "bg-muted-foreground/20"}`}
            style={{ height: `${Math.max(count ? 18 : 8, (count / max) * 100)}%` }}
          />
        ))}
      </div>
      {compact ? null : (
        <div className="flex gap-1.5 font-mono text-[10px] text-muted-foreground">
          {labels.map((label, index) => (
            <span key={label} className="flex-1 text-center">
              {label}
              <span className="block text-foreground/80">{trend[index]}</span>
            </span>
          ))}
        </div>
      )}
    </div>
  );
}

function Stat({ label, value, tone }: { label: string; value: string | number; tone?: "danger" }) {
  return (
    <div className="rounded-md border border-admin-border bg-background/55 px-3 py-2">
      <p className="font-mono text-[10px] uppercase tracking-[0.08em] text-muted-foreground">{label}</p>
      <p className={`mt-0.5 text-lg font-semibold tabular-nums ${tone === "danger" ? "text-destructive" : ""}`}>{value}</p>
    </div>
  );
}

export function CrmAccountSheet({ account, onOpenChange }: { account: CrmAccount | null; onOpenChange: (open: boolean) => void }) {
  const now = Date.now();
  return (
    <Sheet open={!!account} onOpenChange={onOpenChange}>
      <SheetContent className="w-full overflow-y-auto sm:max-w-lg" data-testid="crm-account-sheet">
        {account ? (
          <>
            <SheetHeader>
              <SheetTitle className="pr-8">{account.customer.name}</SheetTitle>
              <SheetDescription>
                {[account.customer.organization, account.customer.email, account.customer.segment].filter(Boolean).join(" · ") || "No contact details yet"}
              </SheetDescription>
            </SheetHeader>
            <div className="space-y-5 px-4 pb-6">
              <section aria-labelledby="crm-health-heading" className="space-y-2">
                <div className="flex items-center justify-between gap-2">
                  <h3 id="crm-health-heading" className="text-sm font-semibold">Account health</h3>
                  <div className="flex gap-1.5">
                    <Badge variant="outline" className="font-mono text-[10px]">{account.customer.status}</Badge>
                    <Badge variant={crmHealthVariant(account.health.level)} className="font-mono text-[10px]">
                      {CRM_HEALTH_LABELS[account.health.level]}
                    </Badge>
                  </div>
                </div>
                <ul className="list-disc space-y-0.5 pl-5 text-sm text-muted-foreground">
                  {account.health.reasons.map((reason) => (
                    <li key={reason}>{reason}</li>
                  ))}
                </ul>
              </section>

              <section aria-labelledby="crm-pipeline-heading" className="space-y-2">
                <h3 id="crm-pipeline-heading" className="text-sm font-semibold">Pipeline</h3>
                <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
                  <Stat label="Open" value={account.pipeline.open} />
                  <Stat label="Past due" value={account.pipeline.overdue} tone={account.pipeline.overdue ? "danger" : undefined} />
                  <Stat label="Won" value={account.pipeline.won} />
                  <Stat label="Lost" value={account.pipeline.lost} />
                </div>
                <p className="text-sm text-muted-foreground">Open value: <span className="text-foreground">{formatCrmMoney(account.pipeline.openValueCents)}</span></p>
                {account.deals.length ? (
                  <ul className="divide-y divide-admin-border rounded-md border border-admin-border text-sm">
                    {account.deals.map((deal) => {
                      const overdue = isOpenCrmDeal(deal) && deal.dueAt !== null && Date.parse(deal.dueAt) < now;
                      return (
                        <li key={deal.id} className="flex items-center justify-between gap-3 px-3 py-2">
                          <div className="min-w-0">
                            <p className="truncate">{deal.title}</p>
                            <p className="text-xs text-muted-foreground">
                              {[deal.owner, deal.nextAction ? `Next: ${deal.nextAction}` : null, deal.dueAt ? `due ${formatCrmDate(deal.dueAt)}` : null]
                                .filter(Boolean)
                                .join(" · ") || "No next action"}
                            </p>
                          </div>
                          <div className="flex shrink-0 items-center gap-2">
                            {deal.amountCents !== null ? (
                              <span className="tabular-nums text-muted-foreground">{formatCrmMoney({ [deal.currency ?? "—"]: deal.amountCents })}</span>
                            ) : null}
                            <Badge variant={overdue ? "destructive" : "outline"} className="font-mono text-[10px]">
                              {overdue ? "past due" : deal.stage ? crmStageLabel(deal.stage) : (deal.status ?? "open")}
                            </Badge>
                          </div>
                        </li>
                      );
                    })}
                  </ul>
                ) : (
                  <p className="text-sm text-muted-foreground">No deals name this account as counterparty.</p>
                )}
              </section>

              <section aria-labelledby="crm-activity-heading" className="space-y-2">
                <h3 id="crm-activity-heading" className="text-sm font-semibold">Activity, last {CRM_TREND_MONTHS} months</h3>
                <CrmTrendBars trend={account.trend} />
                {account.activity.length ? (
                  <ul className="divide-y divide-admin-border rounded-md border border-admin-border text-sm">
                    {account.activity.slice(0, 12).map((item) => (
                      <li key={item.id} className="flex items-center justify-between gap-3 px-3 py-2">
                        <span className="min-w-0 truncate">
                          <span className="mr-2 font-mono text-[10px] uppercase text-muted-foreground">{item.kind}</span>
                          {item.label}
                        </span>
                        <span className="shrink-0 text-xs text-muted-foreground">{formatCrmDate(item.at)}</span>
                      </li>
                    ))}
                  </ul>
                ) : (
                  <p className="text-sm text-muted-foreground">No emails, orders, invoices, tickets, or requests linked to this account.</p>
                )}
              </section>

              <p className="font-mono text-[10px] text-muted-foreground">
                customer {account.customer.id} · updated {formatCrmDate(account.customer.updatedAt)}
              </p>
            </div>
          </>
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
