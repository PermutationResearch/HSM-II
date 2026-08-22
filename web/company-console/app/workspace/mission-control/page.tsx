"use client";

import { useEffect, useMemo, useState } from "react";
import Link from "next/link";
import { AlertTriangle, CheckCircle2, CirclePause, Play, ReceiptText, Settings2 } from "lucide-react";

import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { Input } from "@/app/components/ui/input";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { readKnownValue } from "@/app/lib/known-value";
import type {
  HsmAdmissionDecision,
  HsmAdmissionOverrideEntry,
  HsmAdmissionOverrideReceipt,
  HsmAdmissionPolicyInput,
  HsmAdmissionState,
} from "@/app/lib/hsm-api-types";
import {
  useAdmissionControl,
  useAdmissionCoordinationEvidence,
  useAdmissionLeaseConflicts,
  useAdmissionOverrides,
  useAdmissionSelectionDecisions,
  useAdmissionClaims,
  useAdmissionMemoryEvidence,
  useApplyAdmissionOverride,
  useConfirmAdmissionPolicy,
  usePreviewAdmissionPolicy,
  useRollbackAdmissionOverride,
} from "@/app/lib/hsm-queries";

/**
 * An override mutation the operator has requested but not yet confirmed.
 * Overrides are authenticated and receipt-backed, so nothing is sent until the
 * operator confirms the restated consequence.
 */
type PendingOverride = {
  kind: "hold" | "release" | "rollback";
  taskId: string;
  title: string;
  reason: string;
  /** Only for a rollback: the override row being reverted. */
  overrideId?: string;
};

const STATE_ORDER: HsmAdmissionState[] = [
  "reconcile",
  "needs_human",
  "needs_setup",
  "ready",
  "running",
  "held",
  "blocked",
];

const STATE_COPY = {
  ready: { title: "Ready now", description: "All currently observed admission checks pass." },
  needs_setup: { title: "Needs setup", description: "An operator configuration or evidence refresh is required." },
  running: { title: "Running", description: "Work is already active; inspect its run and receipts." },
  needs_human: { title: "Needs your decision", description: "Company policy requires a human judgment." },
  held: { title: "Held by you", description: "An operator override withholds this candidate. Release it or roll the override back." },
  blocked: { title: "Blocked", description: "A dependency, gate, limit, or recommendation check prevents admission." },
  reconcile: { title: "Reconcile", description: "The recorded outcome is ambiguous; do not retry blindly." },
} satisfies Record<HsmAdmissionState, { title: string; description: string }>;

const REASON_COPY = {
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
} satisfies Record<string, string>;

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
          {readKnownValue(REASON_COPY, decision.primaryReasonCode) ?? decision.primaryReasonCode.replaceAll("_", " ")}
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
  const leaseEvidence = useAdmissionLeaseConflicts(apiBase, companyId);
  const coordinationEvidence = useAdmissionCoordinationEvidence(apiBase, companyId);
  const selectionEvidence = useAdmissionSelectionDecisions(apiBase, companyId);
  const claimsEvidence = useAdmissionClaims(apiBase, companyId);
  const memoryEvidence = useAdmissionMemoryEvidence(apiBase, companyId);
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
  const overrides = useAdmissionOverrides(apiBase, companyId);
  const applyOverride = useApplyAdmissionOverride(apiBase, companyId ?? "");
  const rollbackOverride = useRollbackAdmissionOverride(apiBase, companyId ?? "");
  const [overrideTaskId, setOverrideTaskId] = useState("");
  const [overrideReason, setOverrideReason] = useState("");
  const [pendingOverride, setPendingOverride] = useState<PendingOverride | null>(null);
  const [overrideReceipt, setOverrideReceipt] = useState<HsmAdmissionOverrideReceipt | null>(null);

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

  const titleByTask = useMemo(() => {
    const byTask = new Map<string, string>();
    for (const decision of admission.data?.decisions ?? []) byTask.set(decision.taskId, decision.title);
    return byTask;
  }, [admission.data?.decisions]);
  const overrideBusy = applyOverride.isPending || rollbackOverride.isPending;
  const overrideError = applyOverride.error ?? rollbackOverride.error;
  const trimmedOverrideReason = overrideReason.trim();

  const requestOverride = (pending: Omit<PendingOverride, "reason">) => {
    setOverrideReceipt(null);
    setPendingOverride({ ...pending, reason: trimmedOverrideReason });
  };

  const confirmPendingOverride = () => {
    if (!pendingOverride || !pendingOverride.reason) return;
    const onSuccess = (receipt: HsmAdmissionOverrideReceipt) => {
      setOverrideReceipt(receipt);
      setPendingOverride(null);
      setOverrideReason("");
    };
    if (pendingOverride.kind === "rollback" && pendingOverride.overrideId) {
      rollbackOverride.mutate(
        { override_id: pendingOverride.overrideId, reason: pendingOverride.reason },
        { onSuccess },
      );
      return;
    }
    applyOverride.mutate(
      {
        task_id: pendingOverride.taskId,
        directive: pendingOverride.kind === "release" ? "release" : "hold",
        reason: pendingOverride.reason,
      },
      { onSuccess },
    );
  };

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
                    {readKnownValue(REASON_COPY, nextDecision.primaryReasonCode) ?? nextDecision.primaryReasonCode.replaceAll("_", " ")}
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
                    <p className="mt-2 text-sm text-amber-400">Still blocking: {readKnownValue(REASON_COPY, preview.data.after.blockingReason) ?? preview.data.after.blockingReason.replaceAll("_", " ")}</p>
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

      <section aria-labelledby="parallel-safety-title" className="space-y-4" data-testid="admission-parallel-safety">
        <div>
          <h2 id="parallel-safety-title" className="text-lg font-semibold">Parallel-safety evidence</h2>
          <p className="mt-1 text-sm text-muted-foreground">
            Broker-backed file leases and coordination acknowledgements are the evidence for widening parallel work.
            Chat and presence never grant authority; these views change nothing.
          </p>
        </div>
        <div className="grid gap-6 lg:grid-cols-2">
          <Card className="border-admin-border bg-card/80" data-testid="admission-lease-evidence">
            <CardHeader>
              <CardTitle className="text-base">File leases</CardTitle>
              <CardDescription>
                Exclusive holds right now and acquisition conflicts from the last 24 hours.
              </CardDescription>
            </CardHeader>
            <CardContent className="space-y-4 text-sm">
              {leaseEvidence.isLoading ? <p className="text-muted-foreground">Checking the lease ledger…</p> : null}
              {leaseEvidence.error ? (
                <p role="alert" className="text-destructive">
                  {leaseEvidence.error instanceof Error ? leaseEvidence.error.message : String(leaseEvidence.error)}
                </p>
              ) : null}
              {leaseEvidence.data ? (
                <>
                  {leaseEvidence.data.truncated ? <Badge variant="outline">Truncated list</Badge> : null}
                  <div>
                    <h3 className="text-xs font-medium uppercase tracking-[0.12em] text-muted-foreground">
                      Active exclusive holds · {leaseEvidence.data.active_exclusive.length}
                    </h3>
                    {leaseEvidence.data.active_exclusive.length ? (
                      <ul className="mt-2 space-y-1">
                        {leaseEvidence.data.active_exclusive.map((lease) => (
                          <li key={`${lease.agent_id}:${lease.path}`} className="flex flex-wrap items-baseline gap-x-2">
                            <span className="break-all font-mono text-xs">{lease.path}</span>
                            <span className="text-xs text-muted-foreground">
                              held by {lease.agent_id} until {new Date(lease.expires_at).toLocaleTimeString()}
                            </span>
                          </li>
                        ))}
                      </ul>
                    ) : (
                      <p className="mt-2 text-muted-foreground">No file is exclusively held right now.</p>
                    )}
                  </div>
                  <div>
                    <h3 className="text-xs font-medium uppercase tracking-[0.12em] text-muted-foreground">
                      Recent conflicts · {leaseEvidence.data.recent_conflicts.length}
                    </h3>
                    {leaseEvidence.data.recent_conflicts.length ? (
                      <ul className="mt-2 space-y-1">
                        {leaseEvidence.data.recent_conflicts.map((conflict, index) => (
                          <li key={`${conflict.agent_id}:${conflict.path}:${index}`} className="flex flex-wrap items-baseline gap-x-2">
                            <span className="break-all font-mono text-xs">{conflict.path}</span>
                            <span className="text-xs text-muted-foreground">
                              refused for {conflict.agent_id} at {new Date(conflict.at).toLocaleTimeString()}
                            </span>
                          </li>
                        ))}
                      </ul>
                    ) : (
                      <p className="mt-2 text-muted-foreground">No lease conflicts in the last 24 hours.</p>
                    )}
                  </div>
                </>
              ) : null}
            </CardContent>
          </Card>

          <Card className="border-admin-border bg-card/80" data-testid="admission-coordination-evidence">
            <CardHeader>
              <CardTitle className="text-base">Coordination health</CardTitle>
              <CardDescription>
                {coordinationEvidence.data
                  ? `Delivery and acknowledgement evidence per active channel, last ${coordinationEvidence.data.window_hours} hours. Overdue means unacknowledged past ${coordinationEvidence.data.ack_deadline_minutes} minutes.`
                  : "Delivery and acknowledgement evidence per active channel."}
              </CardDescription>
            </CardHeader>
            <CardContent className="space-y-4 text-sm">
              {coordinationEvidence.isLoading ? <p className="text-muted-foreground">Checking channel evidence…</p> : null}
              {coordinationEvidence.error ? (
                <p role="alert" className="text-destructive">
                  {coordinationEvidence.error instanceof Error
                    ? coordinationEvidence.error.message
                    : String(coordinationEvidence.error)}
                </p>
              ) : null}
              {coordinationEvidence.data ? (
                coordinationEvidence.data.channels.length ? (
                  <>
                  {coordinationEvidence.data.truncated ? <Badge variant="outline">Truncated list</Badge> : null}
                  <ul className="space-y-3">
                    {coordinationEvidence.data.channels.map((channel) => (
                      <li key={channel.channel_id} className="space-y-1 border-t border-admin-border pt-3 first:border-t-0 first:pt-0">
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="font-medium">{channel.name ?? channel.bead_id ?? channel.kind}</span>
                          <Badge variant="outline">{channel.kind}</Badge>
                          {channel.unacked_overdue > 0 ? (
                            <Badge variant="destructive">{channel.unacked_overdue} overdue</Badge>
                          ) : null}
                        </div>
                        <p className="text-xs text-muted-foreground">
                          {channel.messages} message{channel.messages === 1 ? "" : "s"} from {channel.distinct_senders} sender
                          {channel.distinct_senders === 1 ? "" : "s"} · {channel.acked_messages} acknowledged
                          {channel.max_delivery_lag != null && channel.max_delivery_lag > 0
                            ? ` · worst delivery lag ${channel.max_delivery_lag}`
                            : ""}
                        </p>
                      </li>
                    ))}
                  </ul>
                  </>
                ) : (
                  <p className="text-muted-foreground">No channel activity in the window.</p>
                )
              ) : null}
            </CardContent>
          </Card>
        </div>
      </section>

      <section aria-labelledby="selector-evidence-title" className="space-y-4" data-testid="admission-selector-evidence">
        <div>
          <h2 id="selector-evidence-title" className="text-lg font-semibold">Selector decision evidence</h2>
          <p className="mt-1 text-sm text-muted-foreground">
            Why the explainable selector admitted each candidate, which decisions became claims, and the memory
            snapshots they rested on. Advisory only; chat and presence never grant authority, and these views change nothing.
          </p>
        </div>
        <div className="grid gap-6 lg:grid-cols-3">
          <Card className="border-admin-border bg-card/80" data-testid="admission-selection-evidence">
            <CardHeader>
              <CardTitle className="text-base">Score explanations</CardTitle>
              <CardDescription>Recent capability-aware selection decisions and why they scored.</CardDescription>
            </CardHeader>
            <CardContent className="space-y-3 text-sm">
              {selectionEvidence.isLoading ? <p className="text-muted-foreground">Checking selection decisions…</p> : null}
              {selectionEvidence.error ? (
                <p role="alert" className="text-destructive">
                  {selectionEvidence.error instanceof Error ? selectionEvidence.error.message : String(selectionEvidence.error)}
                </p>
              ) : null}
              {selectionEvidence.data ? (
                <>
                  {selectionEvidence.data.truncated ? <Badge variant="outline">Truncated list</Badge> : null}
                  {selectionEvidence.data.decisions.length ? (
                    <ul className="space-y-2">
                      {selectionEvidence.data.decisions.map((decision) => (
                        <li key={decision.decision_id} className="space-y-1 border-t border-admin-border pt-2 first:border-t-0 first:pt-0">
                          <div className="flex flex-wrap items-center gap-2">
                            <Badge variant="outline">score {decision.score}</Badge>
                            <span className="text-xs text-muted-foreground">
                              fit {decision.capability_fit} · {decision.selector_version}
                            </span>
                          </div>
                          <p className="text-xs text-muted-foreground">
                            {decision.agent_ref ? `agent ${decision.agent_ref} · ` : ""}
                            {new Date(decision.at).toLocaleTimeString()}
                          </p>
                        </li>
                      ))}
                    </ul>
                  ) : (
                    <p className="text-muted-foreground">No selection decisions in the window.</p>
                  )}
                </>
              ) : null}
            </CardContent>
          </Card>

          <Card className="border-admin-border bg-card/80" data-testid="admission-claims-evidence">
            <CardHeader>
              <CardTitle className="text-base">Claims</CardTitle>
              <CardDescription>Which scored decisions became claimed operations, and how they resolved.</CardDescription>
            </CardHeader>
            <CardContent className="space-y-3 text-sm">
              {claimsEvidence.isLoading ? <p className="text-muted-foreground">Checking claim handoffs…</p> : null}
              {claimsEvidence.error ? (
                <p role="alert" className="text-destructive">
                  {claimsEvidence.error instanceof Error ? claimsEvidence.error.message : String(claimsEvidence.error)}
                </p>
              ) : null}
              {claimsEvidence.data ? (
                <>
                  {claimsEvidence.data.truncated ? <Badge variant="outline">Truncated list</Badge> : null}
                  {claimsEvidence.data.claims.length ? (
                    <ul className="space-y-2">
                      {claimsEvidence.data.claims.map((claim) => (
                        <li key={claim.operation_id} className="space-y-1 border-t border-admin-border pt-2 first:border-t-0 first:pt-0">
                          <div className="flex flex-wrap items-center gap-2">
                            <Badge variant="outline">{claim.operation}</Badge>
                            <Badge variant={claim.operation_status === "applied" ? "outline" : "destructive"}>
                              {claim.operation_status}
                            </Badge>
                            <span className="text-xs text-muted-foreground">score {claim.score}</span>
                          </div>
                          <p className="text-xs text-muted-foreground">
                            claimed {new Date(claim.claimed_at).toLocaleTimeString()}
                          </p>
                        </li>
                      ))}
                    </ul>
                  ) : (
                    <p className="text-muted-foreground">No claim handoffs in the window.</p>
                  )}
                </>
              ) : null}
            </CardContent>
          </Card>

          <Card className="border-admin-border bg-card/80" data-testid="admission-memory-evidence">
            <CardHeader>
              <CardTitle className="text-base">Memory evidence</CardTitle>
              <CardDescription>Gate and capacity snapshots behind selection, with freshness.</CardDescription>
            </CardHeader>
            <CardContent className="space-y-3 text-sm">
              {memoryEvidence.isLoading ? <p className="text-muted-foreground">Checking memory evidence…</p> : null}
              {memoryEvidence.error ? (
                <p role="alert" className="text-destructive">
                  {memoryEvidence.error instanceof Error ? memoryEvidence.error.message : String(memoryEvidence.error)}
                </p>
              ) : null}
              {memoryEvidence.data ? (
                <>
                  {memoryEvidence.data.truncated ? <Badge variant="outline">Truncated list</Badge> : null}
                  {memoryEvidence.data.evidence.length ? (
                    <ul className="space-y-2">
                      {memoryEvidence.data.evidence.map((item) => (
                        <li key={item.evidence_id} className="space-y-1 border-t border-admin-border pt-2 first:border-t-0 first:pt-0">
                          <div className="flex flex-wrap items-center gap-2">
                            <span className="font-medium">{item.bead_id}</span>
                            {item.stale ? <Badge variant="destructive">stale</Badge> : <Badge variant="outline">fresh</Badge>}
                          </div>
                          <p className="text-xs text-muted-foreground">
                            captured {new Date(item.captured_at).toLocaleTimeString()} · rev {item.source_revision}
                          </p>
                        </li>
                      ))}
                    </ul>
                  ) : (
                    <p className="text-muted-foreground">No memory evidence in the window.</p>
                  )}
                </>
              ) : null}
            </CardContent>
          </Card>
        </div>
      </section>

      <section aria-labelledby="operator-overrides-title" className="space-y-4">
        <div>
          <h2 id="operator-overrides-title" className="text-lg font-semibold">Operator overrides</h2>
          <p className="mt-1 text-sm text-muted-foreground">
            Withhold a candidate from admission, release it again, or roll an override back. Every action is
            authenticated and receipt-backed. An override withholds admission; it never grants it.
          </p>
        </div>

        <Card className="border-admin-border bg-card/80" data-testid="admission-override-controls">
          <CardHeader>
            <CardTitle className="text-base">Hold or release a candidate</CardTitle>
            <CardDescription>
              A reason is required and is stored on the receipt. Releasing only clears an operator hold — it cannot
              force a candidate past dependencies, gates, evidence, capacity, or budget.
            </CardDescription>
          </CardHeader>
          <CardContent className="space-y-4 text-sm">
            <div className="grid gap-3 sm:grid-cols-2">
              <label className="space-y-1">
                <span className="font-medium">Candidate</span>
                <select
                  className="flex h-11 w-full border border-admin-border bg-background px-3 text-sm"
                  aria-label="Candidate to hold"
                  value={overrideTaskId}
                  onChange={(event) => setOverrideTaskId(event.target.value)}
                >
                  <option value="">Select a candidate…</option>
                  {(admission.data?.decisions ?? []).map((decision) => (
                    <option key={decision.taskId} value={decision.taskId}>
                      {decision.title}
                    </option>
                  ))}
                </select>
              </label>
              <label className="space-y-1">
                <span className="font-medium">Reason</span>
                <Input
                  value={overrideReason}
                  placeholder="Required — recorded on the receipt"
                  maxLength={500}
                  onChange={(event) => {
                    setOverrideReason(event.target.value);
                    setPendingOverride(null);
                  }}
                />
              </label>
            </div>

            <div className="flex flex-wrap items-center gap-3">
              <Button
                variant="outline"
                disabled={!overrideTaskId || !trimmedOverrideReason || overrideBusy}
                onClick={() => requestOverride({
                  kind: "hold",
                  taskId: overrideTaskId,
                  title: titleByTask.get(overrideTaskId) ?? overrideTaskId,
                })}
              >
                Hold candidate
              </Button>
              {!trimmedOverrideReason ? (
                <span className="text-xs text-muted-foreground">Give a reason to enable an override.</span>
              ) : null}
            </div>

            {pendingOverride ? (
              <div
                className="space-y-3 border border-admin-border bg-background/60 p-3"
                data-testid="admission-override-confirm"
              >
                <p className="font-medium">
                  {pendingOverride.kind === "hold"
                    ? `Hold “${pendingOverride.title}”?`
                    : pendingOverride.kind === "release"
                      ? `Release “${pendingOverride.title}”?`
                      : `Roll back the override on “${pendingOverride.title}”?`}
                </p>
                <p className="text-xs text-muted-foreground">
                  {pendingOverride.kind === "hold"
                    ? "This withholds the candidate from admission until you release it or roll this override back."
                    : pendingOverride.kind === "release"
                      ? "This clears the operator hold. Company OS still rechecks every other admission condition."
                      : "This reverts that override as a correction and keeps both actions in the ledger."}
                  {" "}Recorded with a governance receipt. Reason: “{pendingOverride.reason}”.
                </p>
                <div className="flex flex-wrap items-center gap-3">
                  <Button disabled={overrideBusy} onClick={confirmPendingOverride}>
                    {overrideBusy ? "Recording…" : `Confirm ${pendingOverride.kind}`}
                  </Button>
                  <Button variant="outline" disabled={overrideBusy} onClick={() => setPendingOverride(null)}>
                    Cancel
                  </Button>
                </div>
              </div>
            ) : null}

            {overrideError ? (
              <div className="flex items-start gap-2 border border-destructive/40 bg-destructive/10 p-3" role="alert">
                <AlertTriangle className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
                <span>{overrideError instanceof Error ? overrideError.message : String(overrideError)}</span>
              </div>
            ) : null}

            {overrideReceipt ? (
              <div
                className="flex items-start gap-2 border border-admin-border bg-background/60 p-3"
                data-testid="admission-override-receipt"
              >
                <ReceiptText className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
                <span>
                  Recorded {overrideReceipt.action} · receipt {overrideReceipt.receiptId} ·{" "}
                  {overrideReceipt.held ? "candidate is held" : "candidate is not held"}
                </span>
              </div>
            ) : null}
          </CardContent>
        </Card>

        <Card className="border-admin-border bg-card/80" data-testid="admission-override-ledger">
          <CardHeader>
            <CardTitle className="text-base">Overrides in force</CardTitle>
            <CardDescription>
              {overrides.data?.authority ?? "An operator override withholds admission; it never grants it."}
            </CardDescription>
          </CardHeader>
          <CardContent className="space-y-3 text-sm">
            {overrides.isLoading ? <p className="text-muted-foreground">Checking operator overrides…</p> : null}
            {overrides.error ? (
              <p role="alert" className="text-destructive">
                {overrides.error instanceof Error ? overrides.error.message : String(overrides.error)}
              </p>
            ) : null}
            {overrides.data ? (
              overrides.data.effective.length ? (
                <ul className="space-y-3">
                  {overrides.data.effective.map((entry: HsmAdmissionOverrideEntry) => (
                    <li key={entry.id} className="space-y-2 border-t border-admin-border pt-3 first:border-t-0 first:pt-0">
                      <div className="flex flex-wrap items-center gap-2">
                        <Badge variant={entry.action === "hold" ? "destructive" : "outline"}>{entry.action}</Badge>
                        <span className="font-medium">{titleByTask.get(entry.task_id) ?? entry.task_id}</span>
                      </div>
                      <p className="text-xs text-muted-foreground">
                        by {entry.actor} · “{entry.reason}” · receipt {entry.receipt_id}
                      </p>
                      <div className="flex flex-wrap items-center gap-2">
                        {entry.action === "hold" ? (
                          <Button
                            size="sm"
                            variant="outline"
                            disabled={!trimmedOverrideReason || overrideBusy}
                            onClick={() => requestOverride({
                              kind: "release",
                              taskId: entry.task_id,
                              title: titleByTask.get(entry.task_id) ?? entry.task_id,
                            })}
                          >
                            Release
                          </Button>
                        ) : null}
                        <Button
                          size="sm"
                          variant="outline"
                          disabled={!trimmedOverrideReason || overrideBusy}
                          onClick={() => requestOverride({
                            kind: "rollback",
                            taskId: entry.task_id,
                            title: titleByTask.get(entry.task_id) ?? entry.task_id,
                            overrideId: entry.id,
                          })}
                        >
                          Roll back
                        </Button>
                      </div>
                    </li>
                  ))}
                </ul>
              ) : (
                <p className="text-muted-foreground">No operator overrides are in force.</p>
              )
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
