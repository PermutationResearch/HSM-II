"use client";

import { useState } from "react";
import { Check, ExternalLink, Loader2, Mail, Pencil, X } from "lucide-react";

import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/app/components/ui/dialog";
import { Input } from "@/app/components/ui/input";
import { Label } from "@/app/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/app/components/ui/select";
import {
  CRM_DEAL_STAGES,
  CRM_STAGE_LABELS,
  crmStageLabel,
  crmSuggestionDefaults,
  formatCrmMoney,
  isCrmDealStage,
  type CrmDealEdits,
  type CrmSuggestion,
} from "@/app/lib/crm-model";
import { formatCrmDate } from "@/app/components/workspace/crm/CrmPanels";

type Handlers = {
  onAccept: (suggestion: CrmSuggestion, edits: CrmDealEdits) => Promise<void>;
  onDismiss: (suggestion: CrmSuggestion) => Promise<void>;
};

function parseDollars(value: string): number | null | "invalid" {
  const trimmed = value.replace(/[\s$,]/g, "");
  if (!trimmed) return null;
  const amount = Number(trimmed);
  return Number.isFinite(amount) && amount >= 0 ? Math.round(amount * 100) : "invalid";
}

function EditSuggestionDialog({
  suggestion,
  onClose,
  onAccept,
}: {
  suggestion: CrmSuggestion;
  onClose: () => void;
  onAccept: Handlers["onAccept"];
}) {
  const defaults = crmSuggestionDefaults(suggestion);
  const [title, setTitle] = useState(defaults.title);
  const [stage, setStage] = useState<string>(defaults.stage);
  const [amount, setAmount] = useState(defaults.amountCents === null ? "" : String(defaults.amountCents / 100));
  const [nextAction, setNextAction] = useState(defaults.nextAction);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  const submit = async () => {
    const amountCents = parseDollars(amount);
    if (amountCents === "invalid") {
      setError("Annual value must be a positive number.");
      return;
    }
    if (!isCrmDealStage(stage)) {
      setError("Pick a stage.");
      return;
    }
    if (!title.trim()) {
      setError("Account name is required.");
      return;
    }
    setSaving(true);
    setError(null);
    try {
      await onAccept(suggestion, { title: title.trim(), stage, amountCents, nextAction });
      onClose();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "The deal could not be saved.");
    } finally {
      setSaving(false);
    }
  };

  return (
    <Dialog open onOpenChange={(open) => (open ? undefined : onClose())}>
      <DialogContent className="sm:max-w-md" data-testid="crm-suggestion-edit">
        <DialogHeader>
          <DialogTitle>Edit and accept</DialogTitle>
          <DialogDescription>Saved as a confirmed deal. Later emails can still suggest a stage change.</DialogDescription>
        </DialogHeader>
        <form
          className="space-y-3"
          onSubmit={(event) => {
            event.preventDefault();
            void submit();
          }}
        >
          <div className="space-y-1">
            <Label htmlFor="crm-suggestion-title">Account</Label>
            <Input id="crm-suggestion-title" value={title} onChange={(event) => setTitle(event.target.value)} autoFocus />
          </div>
          <div className="grid gap-3 sm:grid-cols-2">
            <div className="space-y-1">
              <Label htmlFor="crm-suggestion-stage">Stage</Label>
              <Select value={stage} onValueChange={setStage}>
                <SelectTrigger id="crm-suggestion-stage">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {CRM_DEAL_STAGES.map((value) => (
                    <SelectItem key={value} value={value}>
                      {CRM_STAGE_LABELS[value]}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
            <div className="space-y-1">
              <Label htmlFor="crm-suggestion-amount">Annual value</Label>
              <Input id="crm-suggestion-amount" inputMode="decimal" value={amount} onChange={(event) => setAmount(event.target.value)} placeholder="e.g. 4752" />
            </div>
          </div>
          <div className="space-y-1">
            <Label htmlFor="crm-suggestion-next">Next action</Label>
            <Input id="crm-suggestion-next" value={nextAction} onChange={(event) => setNextAction(event.target.value)} />
          </div>
          {error ? (
            <p className="text-sm text-destructive" role="alert">
              {error}
            </p>
          ) : null}
          <DialogFooter>
            <Button type="button" variant="outline" onClick={onClose}>
              Cancel
            </Button>
            <Button type="submit" disabled={saving}>
              {saving ? <Loader2 className="size-4 animate-spin" /> : null}
              Accept deal
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

function SuggestionRow({ suggestion, onAccept, onDismiss }: { suggestion: CrmSuggestion } & Handlers) {
  const [busy, setBusy] = useState<"accept" | "dismiss" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [editing, setEditing] = useState(false);
  const { capture, existing } = suggestion;
  const info = capture.capture;

  const run = async (kind: "accept" | "dismiss") => {
    setBusy(kind);
    setError(null);
    try {
      if (kind === "accept") await onAccept(suggestion, crmSuggestionDefaults(suggestion));
      else await onDismiss(suggestion);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "The change could not be saved.");
    } finally {
      setBusy(null);
    }
  };

  return (
    <li className="space-y-1.5 px-3 py-2.5" data-testid="crm-suggestion">
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="min-w-0 space-y-0.5">
          <p className="flex flex-wrap items-center gap-1.5 font-medium">
            {capture.title}
            <Badge variant={suggestion.kind === "new" ? "secondary" : "outline"} className="font-mono text-[10px]">
              {suggestion.kind === "new" ? "New deal" : `${crmStageLabel(existing?.stage ?? null)} → ${crmStageLabel(capture.stage)}`}
            </Badge>
            {suggestion.kind === "new" ? (
              <Badge variant="outline" className="font-mono text-[10px]">
                {crmStageLabel(capture.stage)}
              </Badge>
            ) : null}
          </p>
          <p className="text-xs text-muted-foreground">
            {[info?.contactName, info?.partyAddress, capture.units ? `${capture.units} units` : null, capture.amountCents !== null ? `${formatCrmMoney({ [capture.currency ?? "—"]: capture.amountCents })}/yr quoted` : null]
              .filter(Boolean)
              .join(" · ")}
          </p>
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          <Button size="sm" className="h-7" onClick={() => void run("accept")} disabled={busy !== null} data-testid="crm-suggestion-accept">
            {busy === "accept" ? <Loader2 className="size-3.5 animate-spin" /> : <Check className="size-3.5" />}
            Accept
          </Button>
          <Button size="sm" variant="outline" className="h-7" onClick={() => setEditing(true)} disabled={busy !== null} aria-label={`Edit ${capture.title} before accepting`}>
            <Pencil className="size-3.5" />
            Edit
          </Button>
          <Button size="sm" variant="ghost" className="h-7" onClick={() => void run("dismiss")} disabled={busy !== null} aria-label={`Dismiss ${capture.title}`}>
            {busy === "dismiss" ? <Loader2 className="size-3.5 animate-spin" /> : <X className="size-3.5" />}
            Dismiss
          </Button>
        </div>
      </div>
      <p className="text-sm">
        <span className="text-muted-foreground">Why: </span>
        {capture.stageReason ?? "Stage inferred from email"}
        <span className="text-muted-foreground"> · Next: </span>
        {capture.nextAction ?? "Review"}
        {suggestion.daysWaiting !== null && suggestion.daysWaiting >= 7 ? (
          <span className="text-destructive"> · {suggestion.daysWaiting} days without a reply</span>
        ) : null}
      </p>
      <p className="flex flex-wrap items-center gap-3 text-xs text-muted-foreground">
        <span className="inline-flex items-center gap-1">
          <Mail className="size-3" />
          {info?.events.length ?? 0} email{(info?.events.length ?? 0) === 1 ? "" : "s"}, last {formatCrmDate(info?.lastAt ?? null)}
        </span>
        {info?.latestEmailLink ? (
          <a href={info.latestEmailLink} target="_blank" rel="noopener noreferrer" className="inline-flex items-center gap-1 underline-offset-2 hover:underline">
            Open latest email
            <ExternalLink className="size-3" />
          </a>
        ) : null}
      </p>
      {error ? (
        <p className="text-xs text-destructive" role="alert">
          {error}
        </p>
      ) : null}
      {editing ? <EditSuggestionDialog suggestion={suggestion} onClose={() => setEditing(false)} onAccept={onAccept} /> : null}
    </li>
  );
}

export function CrmSuggestionsPanel({
  suggestions,
  notice = null,
  onAccept,
  onDismiss,
}: { suggestions: CrmSuggestion[]; notice?: string | null } & Handlers) {
  const [acceptingAll, setAcceptingAll] = useState(false);
  const [error, setError] = useState<string | null>(null);
  if (suggestions.length === 0) {
    return notice ? (
      <p className="rounded-md border border-admin-border px-3 py-2 text-xs text-destructive" role="alert" data-testid="crm-suggestions-notice">
        {notice}
      </p>
    ) : null;
  }

  const acceptAll = async () => {
    setAcceptingAll(true);
    setError(null);
    try {
      for (const suggestion of suggestions) await onAccept(suggestion, crmSuggestionDefaults(suggestion));
    } catch (cause) {
      setError(cause instanceof Error ? `Stopped: ${cause.message}` : "Stopped on an error.");
    } finally {
      setAcceptingAll(false);
    }
  };

  return (
    <section aria-labelledby="crm-suggestions-heading" className="rounded-md border border-admin-border" data-testid="crm-suggestions">
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-admin-border bg-muted/40 px-3 py-2">
        <div>
          <h2 id="crm-suggestions-heading" className="text-sm font-semibold">
            Suggested from email <span className="font-mono text-xs text-muted-foreground">{suggestions.length}</span>
          </h2>
          <p className="text-xs text-muted-foreground">Captured from the company mailbox. Not counted in the pipeline until you accept.</p>
        </div>
        <Button size="sm" variant="outline" onClick={() => void acceptAll()} disabled={acceptingAll} data-testid="crm-suggestions-accept-all">
          {acceptingAll ? <Loader2 className="size-4 animate-spin" /> : <Check className="size-4" />}
          Accept all
        </Button>
      </div>
      {notice ? (
        <p className="border-b border-admin-border px-3 py-2 text-xs text-destructive" role="alert" data-testid="crm-suggestions-notice">
          {notice}
        </p>
      ) : null}
      {error ? (
        <p className="px-3 pt-2 text-xs text-destructive" role="alert">
          {error}
        </p>
      ) : null}
      <ul className="divide-y divide-admin-border">
        {suggestions.map((suggestion) => (
          <SuggestionRow key={suggestion.capture.id} suggestion={suggestion} onAccept={onAccept} onDismiss={onDismiss} />
        ))}
      </ul>
    </section>
  );
}
