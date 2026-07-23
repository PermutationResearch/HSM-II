"use client";

import { useEffect, useMemo, useState } from "react";
import Link from "next/link";
import { AlertTriangle, CheckCircle2, CirclePause, Play, ReceiptText, Settings2 } from "lucide-react";

import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { Input } from "@/app/components/ui/input";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import type {
  HsmAdmissionDecision,
  HsmAdmissionPolicyInput,
  HsmAdmissionState,
} from "@/app/lib/hsm-api-types";
import {
  useAdmissionControl,
  useConfirmAdmissionPolicy,
  usePreviewAdmissionPolicy,
} from "@/app/lib/hsm-queries";

const STATE_ORDER: HsmAdmissionState[] = [
  "reconcile",
  "needs_human",
  "needs_setup",
  "ready",
  "running",
  "blocked",
];

const STATE_COPY: Record<HsmAdmissionState, { title: string; description: string }> = {
  ready: { title: "Ready now", description: "All currently observed admission checks pass." },
  needs_setup: { title: "Needs setup", description: "An operator configuration or evidence refresh is required." },
  running: { title: "Running", description: "Work is already active; inspect its run and receipts." },
  needs_human: { title: "Needs your decision", description: "Company policy requires a human judgment." },
  blocked: { title: "Blocked", description: "A dependency, gate, limit, or recommendation check prevents admission." },
  reconcile: { title: "Reconcile", description: "The recorded outcome is ambiguous; do not retry blindly." },
};

const REASON_COPY: Record<string, string> = {
  admission_checks_current: "Dependencies, evidence, gates, capacity, and budgets are current.",
  capacity_policy_missing: "Company concurrency and spending policy have not been confirmed.",
  autonomy_disabled: "Autonomous execution is disabled.",
  kill_switch_active: "The company emergency stop is active.",
  company_capacity_exhausted: "Every configured company run slot is occupied.",
  company_daily_budget_exhausted: "The configured daily company budget is exhausted.",
  agent_monthly_budget_exhausted: "The selected agent's monthly budget is exhausted.",
  bead_evidence_not_current: "BR/BV evidence is missing or stale.",
  gates_not_passing: "Required BR gates are not currently passing.",
  dependency_blocked: "An upstream task must finish first.",
  human_approval_required: "This task is explicitly marked for human review.",
  run_active: "A run or in-progress task already owns this work.",
  receipt_outcome_ambiguous: "The latest governed operation needs reconciliation.",
  not_currently_recommended: "The Flywheel does not currently recommend this task for the selected agent.",
};

function dollars(cents: number | null | undefined): string {
  if (cents == null) return "Not configured";
  return new Intl.NumberFormat(undefined, { style: "currency", currency: "USD" }).format(cents / 100);
}

function numberFromDollars(value: string): number | null {
  const amount = Number(value);
  if (!Number.isFinite(amount) || amount <= 0) return null;
  return Math.round(amount * 100);
}

function DecisionRow({ decision }: { decision: HsmAdmissionDecision }) {
  return (
    <li className="grid min-w-0 gap-3 border-t border-admin-border py-4 first:border-t-0 md:grid-cols-[minmax(0,1fr)_auto] md:items-center">
      <div className="min-w-0 space-y-1">
        <div className="flex flex-wrap items-center gap-2">
          <span className="font-mono text-[11px] uppercase tracking-[0.12em] text-muted-foreground">
            {decision.beadId ?? decision.taskId}
          </span>
          <Badge variant="outline">P{decision.priority}</Badge>
          {decision.recommendation?.capabilityFit === "exact" ? <Badge variant="outline">Skills match</Badge> : null}
        </div>
        <p className="break-words text-sm font-medium text-foreground">{decision.title}</p>
        <p className="text-xs leading-relaxed text-muted-foreground">
          {REASON_COPY[decision.primaryReasonCode] ?? decision.primaryReasonCode.replaceAll("_", " ")}
        </p>
      </div>
      <Button asChild size="sm" variant={decision.state === "ready" ? "default" : "outline"}>
        <Link href={`/workspace/issues?focus=${encodeURIComponent(decision.taskId)}`}>
          {decision.nextAction.label}
        </Link>
      </Button>
    </li>
  );
}

export default function WorkspaceMissionControlPage() {
  const { apiBase, companyId } = useWorkspace();
  const [agentRef, setAgentRef] = useState("codex");
  const admission = useAdmissionControl(apiBase, companyId, agentRef);
  const preview = usePreviewAdmissionPolicy(apiBase, companyId ?? "");
  const confirm = useConfirmAdmissionPolicy(apiBase, companyId ?? "");
  const [autonomyEnabled, setAutonomyEnabled] = useState(false);
  const [killSwitch, setKillSwitch] = useState(false);
  const [maxRuns, setMaxRuns] = useState("");
  const [dailyBudget, setDailyBudget] = useState("");
  const [monthlyBudget, setMonthlyBudget] = useState("");
  const [loadedPolicyKey, setLoadedPolicyKey] = useState<string | null>(null);
  const [previewSignature, setPreviewSignature] = useState<string | null>(null);
  const [receiptId, setReceiptId] = useState<string | null>(null);

  const policy = admission.data?.policy;
  useEffect(() => {
    if (!policy) return;
    const key = `${policy.updatedAt ?? "unconfigured"}:${policy.agentRef}`;
    if (loadedPolicyKey === key) return;
    setAutonomyEnabled(policy.autonomyEnabled);
    setKillSwitch(policy.killSwitch);
    setMaxRuns(policy.maxConcurrentRuns == null ? "" : String(policy.maxConcurrentRuns));
    setDailyBudget(policy.dailyBudgetCents == null ? "" : String(policy.dailyBudgetCents / 100));
    setMonthlyBudget(policy.agentMonthlyBudgetCents == null ? "" : String(policy.agentMonthlyBudgetCents / 100));
    setLoadedPolicyKey(key);
  }, [loadedPolicyKey, policy]);

  const policyInput = useMemo<HsmAdmissionPolicyInput | null>(() => {
    const max = Number(maxRuns);
    const daily = numberFromDollars(dailyBudget);
    const monthly = numberFromDollars(monthlyBudget);
    if (!agentRef.trim() || !Number.isInteger(max) || max < 1 || daily == null || monthly == null) return null;
    return {
      agent_ref: agentRef.trim(),
      autonomy_enabled: autonomyEnabled,
      kill_switch: killSwitch,
      max_concurrent_runs: max,
      daily_budget_cents: daily,
      agent_monthly_budget_cents: monthly,
    };
  }, [agentRef, autonomyEnabled, dailyBudget, killSwitch, maxRuns, monthlyBudget]);
  const signature = policyInput ? JSON.stringify(policyInput) : null;
  const previewCurrent = signature != null && signature === previewSignature && preview.data != null;

  const groups = useMemo(() => {
    const grouped = new Map<HsmAdmissionState, HsmAdmissionDecision[]>();
    for (const state of STATE_ORDER) grouped.set(state, []);
    for (const decision of admission.data?.decisions ?? []) grouped.get(decision.state)?.push(decision);
    return grouped;
  }, [admission.data?.decisions]);
  const nextDecision = STATE_ORDER.flatMap((state) => groups.get(state) ?? [])[0] ?? null;

  if (!companyId) return <p className="pc-page-desc">Select a company in the header.</p>;
  if (admission.error) {
    return (
      <div className="space-y-3 rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm" role="alert">
        <p className="font-medium">Admission control could not load.</p>
        <p>{admission.error instanceof Error ? admission.error.message : String(admission.error)}</p>
        <Button variant="outline" onClick={() => admission.refetch()}>Try again</Button>
      </div>
    );
  }

  return (
    <div className="space-y-8">
      <header className="space-y-2 border-b border-admin-border pb-5">
        <p className="pc-page-eyebrow">Company OS · Admission control</p>
        <h1 className="pc-page-title">What can start now?</h1>
        <p className="max-w-3xl text-sm leading-relaxed text-muted-foreground">
          One governed view of task readiness, Flywheel fit, evidence, capacity, budgets, runs, and receipts.
        </p>
      </header>

      {admission.isLoading ? (
        <Card aria-busy="true"><CardContent className="p-6 text-sm text-muted-foreground">Checking live admission evidence…</CardContent></Card>
      ) : null}

      {admission.data ? (
        <section aria-labelledby="admission-summary-title" className="grid gap-6 lg:grid-cols-[minmax(0,1.35fr)_minmax(300px,.65fr)]">
          <Card className="border-admin-border bg-card/80">
            <CardHeader>
              <CardDescription id="admission-summary-title">Next operator decision</CardDescription>
              <CardTitle className="break-words text-xl">
                {nextDecision ? nextDecision.title : "No active work needs attention"}
              </CardTitle>
            </CardHeader>
            <CardContent className="space-y-4">
              {nextDecision ? (
                <>
                  <div className="flex flex-wrap gap-2">
                    <Badge>{STATE_COPY[nextDecision.state].title}</Badge>
                    <Badge variant="outline">{nextDecision.beadId ?? nextDecision.taskId}</Badge>
                  </div>
                  <p className="text-sm leading-relaxed text-muted-foreground">
                    {REASON_COPY[nextDecision.primaryReasonCode] ?? nextDecision.primaryReasonCode.replaceAll("_", " ")}
                  </p>
                  <Button asChild>
                    <Link href={`/workspace/issues?focus=${encodeURIComponent(nextDecision.taskId)}`}>
                      {nextDecision.nextAction.label}
                    </Link>
                  </Button>
                </>
              ) : <p className="text-sm text-muted-foreground">New admission decisions will appear here.</p>}
            </CardContent>
          </Card>

          <div className="grid grid-cols-2 gap-px overflow-hidden border border-admin-border bg-admin-border sm:grid-cols-3 lg:grid-cols-2">
            {STATE_ORDER.map((state) => (
              <div key={state} className="bg-card p-4">
                <div className="text-2xl font-semibold tabular-nums">{admission.data.summary.counts[state] ?? 0}</div>
                <div className="mt-1 text-xs font-medium">{STATE_COPY[state].title}</div>
              </div>
            ))}
          </div>
        </section>
      ) : null}

      <section id="capacity-policy" aria-labelledby="capacity-policy-title" className="scroll-mt-24">
        <Card className="border-admin-border bg-card/80">
          <CardHeader>
            <div className="flex items-start gap-3">
              <Settings2 className="mt-0.5 size-5 text-muted-foreground" aria-hidden="true" />
              <div>
                <CardTitle id="capacity-policy-title" className="text-base">Capacity and spending policy</CardTitle>
                <CardDescription className="mt-1">
                  Preview the operational effect first. Nothing changes until an authenticated owner or admin confirms it.
                </CardDescription>
              </div>
            </div>
          </CardHeader>
          <CardContent className="space-y-6">
            <div className="grid gap-4 md:grid-cols-2 lg:grid-cols-4">
              <label className="space-y-2 text-sm">
                <span className="font-medium">Agent</span>
                <Input value={agentRef} maxLength={128} onChange={(event) => { setAgentRef(event.target.value); setPreviewSignature(null); }} />
              </label>
              <label className="space-y-2 text-sm">
                <span className="font-medium">Tasks running at once</span>
                <Input type="number" min={1} max={64} inputMode="numeric" value={maxRuns} placeholder="Required" onChange={(event) => { setMaxRuns(event.target.value); setPreviewSignature(null); }} />
              </label>
              <label className="space-y-2 text-sm">
                <span className="font-medium">Daily company budget (USD)</span>
                <Input type="number" min="0.01" step="0.01" inputMode="decimal" value={dailyBudget} placeholder="Required" onChange={(event) => { setDailyBudget(event.target.value); setPreviewSignature(null); }} />
              </label>
              <label className="space-y-2 text-sm">
                <span className="font-medium">Monthly agent budget (USD)</span>
                <Input type="number" min="0.01" step="0.01" inputMode="decimal" value={monthlyBudget} placeholder="Required" onChange={(event) => { setMonthlyBudget(event.target.value); setPreviewSignature(null); }} />
              </label>
            </div>

            <div className="flex flex-wrap gap-x-6 gap-y-3 text-sm">
              <label className="flex min-h-11 items-center gap-2">
                <input type="checkbox" checked={autonomyEnabled} onChange={(event) => { setAutonomyEnabled(event.target.checked); setPreviewSignature(null); }} />
                Allow autonomous execution
              </label>
              <label className="flex min-h-11 items-center gap-2">
                <input type="checkbox" checked={killSwitch} onChange={(event) => { setKillSwitch(event.target.checked); setPreviewSignature(null); }} />
                Emergency stop
              </label>
            </div>

            {policy ? (
              <p className="text-xs text-muted-foreground">
                Current: {policy.activeCompanyRuns} active / {policy.maxConcurrentRuns ?? "unconfigured"} allowed · {dollars(policy.dailySpendCents)} used today · {dollars(policy.agentMonthlySpendCents)} used by {policy.agentRef} this month
              </p>
            ) : null}

            <div className="flex flex-wrap items-center gap-3">
              <Button
                variant="outline"
                disabled={!policyInput || preview.isPending}
                onClick={() => {
                  if (!policyInput) return;
                  setReceiptId(null);
                  preview.mutate(policyInput, { onSuccess: () => setPreviewSignature(JSON.stringify(policyInput)) });
                }}
              >
                {preview.isPending ? "Calculating impact…" : "Preview impact"}
              </Button>
              <Button
                disabled={!policyInput || !previewCurrent || confirm.isPending}
                onClick={() => {
                  if (!policyInput || !previewCurrent) return;
                  confirm.mutate(policyInput, { onSuccess: (result) => setReceiptId(result.receiptId) });
                }}
              >
                {confirm.isPending ? "Confirming…" : "Confirm policy"}
              </Button>
              {!policyInput ? <span className="text-xs text-muted-foreground">Enter explicit limits to enable preview.</span> : null}
            </div>

            {preview.error || confirm.error ? (
              <div className="flex items-start gap-2 border border-destructive/40 bg-destructive/10 p-3 text-sm" role="alert">
                <AlertTriangle className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
                <span>{String((preview.error ?? confirm.error) instanceof Error ? (preview.error ?? confirm.error)?.message : preview.error ?? confirm.error)}</span>
              </div>
            ) : null}

            {previewCurrent && preview.data ? (
              <div className="grid gap-4 border-t border-admin-border pt-5 md:grid-cols-[auto_1fr]" aria-live="polite">
                <div className="flex size-12 items-center justify-center border border-admin-border bg-background">
                  {preview.data.after.executableNow > 0 ? <Play className="size-5" aria-hidden="true" /> : <CirclePause className="size-5" aria-hidden="true" />}
                </div>
                <div>
                  <p className="font-medium">
                    {preview.data.after.executableNow} task{preview.data.after.executableNow === 1 ? "" : "s"} would be executable now
                  </p>
                  <p className="mt-1 text-sm text-muted-foreground">
                    {preview.data.receiptAndGateReady} have current receipt-and-gate evidence; {preview.data.stillBlocked} would remain blocked. Live admission is checked again at handoff.
                  </p>
                  {preview.data.after.blockingReason ? (
                    <p className="mt-2 text-sm text-amber-400">Still blocking: {REASON_COPY[preview.data.after.blockingReason] ?? preview.data.after.blockingReason.replaceAll("_", " ")}</p>
                  ) : null}
                </div>
              </div>
            ) : null}

            {receiptId ? (
              <div className="flex items-start gap-3 border border-emerald-500/30 bg-emerald-500/5 p-4 text-sm" role="status">
                <CheckCircle2 className="mt-0.5 size-4 shrink-0 text-emerald-400" aria-hidden="true" />
                <div>
                  <p className="font-medium">Policy confirmed</p>
                  <p className="mt-1 break-all font-mono text-xs text-muted-foreground">Receipt {receiptId}</p>
                </div>
              </div>
            ) : null}
          </CardContent>
        </Card>
      </section>

      {admission.data ? (
        <section aria-labelledby="decision-queue-title" className="space-y-4">
          <div>
            <h2 id="decision-queue-title" className="text-lg font-semibold">Decision queue</h2>
            <p className="mt-1 text-sm text-muted-foreground">Open only the state you need; detailed diagnostics stay out of the primary path.</p>
          </div>
          {STATE_ORDER.map((state) => {
            const decisions = groups.get(state) ?? [];
            if (!decisions.length) return null;
            return (
              <details key={state} className="group border border-admin-border bg-card/60" open={state === nextDecision?.state}>
                <summary className="flex min-h-14 cursor-pointer list-none items-center justify-between gap-4 px-4 py-3 focus-visible:outline focus-visible:outline-2 focus-visible:outline-primary">
                  <span>
                    <span className="font-medium">{STATE_COPY[state].title}</span>
                    <span className="ml-2 text-sm text-muted-foreground">{decisions.length}</span>
                  </span>
                  <span className="text-xs text-muted-foreground">{STATE_COPY[state].description}</span>
                </summary>
                <ul className="border-t border-admin-border px-4">
                  {decisions.map((decision) => <DecisionRow key={decision.taskId} decision={decision} />)}
                </ul>
              </details>
            );
          })}
        </section>
      ) : null}

      <footer className="flex items-center gap-2 border-t border-admin-border pt-4 text-xs text-muted-foreground">
        <ReceiptText className="size-4" aria-hidden="true" />
        Company OS remains the execution authority. BR, BV, Flywheel, Console, and tldraw consume or explain its receipt-backed decisions.
      </footer>
    </div>
  );
}
