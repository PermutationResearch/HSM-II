"use client";

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { AlertTriangle, CheckCircle2, Clock3, FileText, ShieldCheck, XCircle } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { Skeleton } from "@/app/components/ui/skeleton";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { companyOsUrl } from "@/app/lib/company-api-url";
import type { CompanyWorkflowPlan } from "@/app/lib/agent-loop-routines";
import type { HarnessFlightRecord } from "@/app/lib/harness-repair";
import { asArray, asObject, type AgentRunRecord } from "@/app/lib/runtime-contract";
import {
  buildVerifiedTaskRun,
  type CompressedRunOutput,
  type ProofReceipt,
  type ProviderCostBadge,
  type RunExecutionEventRecord,
  type VerifiedContextBudget,
  type VerifiedEvidenceItem,
  type VerifiedMutationProposal,
  type VerifiedRunStatus,
} from "@/app/lib/verified-task-run";

function statusVariant(status: VerifiedRunStatus): "default" | "secondary" | "destructive" | "outline" {
  if (status === "succeeded") return "default";
  if (status === "failed" || status === "blocked") return "destructive";
  if (status === "needs_approval") return "outline";
  return "secondary";
}

function EvidenceRow({ item }: { item: VerifiedEvidenceItem }) {
  return (
    <div className="flex gap-3 rounded border border-admin-border bg-black/10 p-3">
      {item.present ? (
        <CheckCircle2 className="mt-0.5 size-4 shrink-0 text-emerald-400" aria-hidden />
      ) : (
        <XCircle className="mt-0.5 size-4 shrink-0 text-amber-300" aria-hidden />
      )}
      <div className="min-w-0">
        <p className="font-mono text-[11px] text-foreground">
          <span className="sr-only">{item.present ? "Evidence complete: " : "Needs attention: "}</span>
          {item.present ? "Evidence complete" : "Needs attention"} · {item.label}
        </p>
        <p className="mt-1 text-[11px] text-muted-foreground">{item.detail}</p>
      </div>
    </div>
  );
}

function MutationCard({
  proposal,
  onDecide,
  busy,
}: {
  proposal: VerifiedMutationProposal;
  onDecide: (decision: "approved" | "rejected") => void;
  busy: boolean;
}) {
  return (
    <div className="rounded border border-amber-400/30 bg-amber-400/5 p-3">
      <div className="flex flex-wrap items-center gap-2">
        <ShieldCheck className="size-4 text-amber-300" aria-hidden />
        <p className="text-sm font-medium text-foreground">{proposal.title}</p>
        <Badge variant="outline" className="font-mono text-[10px]">
          {proposal.risk}
        </Badge>
        <Badge variant={proposal.status === "rejected" ? "destructive" : "secondary"} className="font-mono text-[10px]">
          {proposal.status}
        </Badge>
      </div>
      <p className="mt-2 text-[12px] text-muted-foreground">{proposal.summary}</p>
      {proposal.status === "pending_approval" ? (
        <div className="mt-3 flex flex-wrap gap-2">
          <Button size="sm" className="h-8 text-xs" disabled={busy} onClick={() => onDecide("approved")}>
            Approve proposed mutation
          </Button>
          <Button size="sm" variant="outline" className="h-8 text-xs" disabled={busy} onClick={() => onDecide("rejected")}>
            Reject proposed mutation
          </Button>
        </div>
      ) : null}
    </div>
  );
}

function CommandOutputCard({ output }: { output: CompressedRunOutput }) {
  return (
    <div className="rounded border border-admin-border/70 bg-black/10 p-3">
      <div className="flex flex-wrap items-center gap-2">
        <p className="font-mono text-[10px] text-foreground">{output.command}</p>
        <Badge variant="outline" className="font-mono text-[10px]">
          Raw available
        </Badge>
        {output.compressed ? (
          <Badge variant="secondary" className="font-mono text-[10px]">
            Compressed
          </Badge>
        ) : null}
        {output.compressionFailed ? (
          <Badge variant="destructive" className="font-mono text-[10px]">
            Compression failed
          </Badge>
        ) : null}
      </div>
      <p className="mt-2 font-mono text-[10px] text-muted-foreground">summarizer {output.summarizer}</p>
      {output.compressionFailed ? (
        <p className="mt-2 text-[12px] text-amber-100">Compression failed; showing raw output</p>
      ) : null}
      <pre className="mt-2 max-h-44 overflow-auto whitespace-pre-wrap rounded border border-admin-border/70 bg-black/20 p-2 font-mono text-[10px] leading-relaxed text-foreground">
        {output.compactOutput}
      </pre>
    </div>
  );
}

function ContextBudgetPanel({ budget }: { budget: VerifiedContextBudget }) {
  return (
    <div className="rounded border border-admin-border bg-black/10 p-3">
      <div className="flex flex-wrap items-center gap-2">
        <p className="font-mono text-[10px] uppercase text-muted-foreground">Context budget</p>
        <Badge variant={budget.exceeded ? "destructive" : "secondary"} className="font-mono text-[10px]">
          {budget.summary}
        </Badge>
        {budget.exceeded ? <span className="sr-only">budget exceeded</span> : null}
      </div>
      <p className="mt-2 font-mono text-[10px] text-foreground">
        {budget.usedContextChars ?? "n/a"} / {budget.maxContextChars ?? "n/a"} chars
      </p>
      <p className="mt-1 font-mono text-[10px] text-muted-foreground">
        {budget.usedToolCalls} / {budget.maxToolCalls ?? "n/a"} tools · {budget.usedEvidenceItems ?? "n/a"} /{" "}
        {budget.maxEvidenceItems ?? "n/a"} evidence · {budget.estimatedTokens ?? "n/a"} tokens
      </p>
    </div>
  );
}

function ProviderCostPanel({ badges }: { badges: ProviderCostBadge[] }) {
  return (
    <div className="rounded border border-admin-border bg-black/10 p-3">
      <p className="font-mono text-[10px] uppercase text-muted-foreground">Provider / cost</p>
      <div className="mt-2 flex flex-wrap gap-2">
        {badges.map((badge) => (
          <Badge
            key={`${badge.kind}-${badge.label}`}
            variant={badge.status === "warning" ? "outline" : badge.status === "unknown" ? "secondary" : "default"}
            className="font-mono text-[10px]"
          >
            {badge.label}: {badge.value}
          </Badge>
        ))}
      </div>
    </div>
  );
}

function proofReceiptVariant(receipt: ProofReceipt): "default" | "secondary" | "destructive" | "outline" {
  if (receipt.tone === "ok") return "default";
  if (receipt.tone === "review") return "outline";
  return "secondary";
}

function ProofReceiptsPanel({ receipts }: { receipts: ProofReceipt[] }) {
  const capturedCount = receipts.filter((receipt) => receipt.captured).length;
  return (
    <Card className="pc-panel border-admin-border">
      <CardHeader className="pb-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <CardTitle className="text-base">Proof receipts</CardTitle>
            <CardDescription>Visible receipts for the layers behind this run: memory, context, tools, policy, reputation, evidence, tasks, and learning.</CardDescription>
          </div>
          <Badge variant={capturedCount === receipts.length ? "default" : "outline"} className="font-mono text-[10px]">
            {capturedCount}/{receipts.length} captured
          </Badge>
        </div>
      </CardHeader>
      <CardContent className="grid gap-2 md:grid-cols-2 xl:grid-cols-4">
        {receipts.map((receipt) => (
          <div key={receipt.id} className="rounded border border-admin-border bg-black/10 p-3">
            <div className="flex items-start justify-between gap-2">
              <div className="flex min-w-0 items-center gap-2">
                {receipt.captured ? (
                  <CheckCircle2 className="size-3.5 shrink-0 text-emerald-400" aria-hidden />
                ) : (
                  <XCircle className="size-3.5 shrink-0 text-muted-foreground" aria-hidden />
                )}
                <p className="truncate text-sm font-medium text-foreground">{receipt.label}</p>
              </div>
              <Badge variant={proofReceiptVariant(receipt)} className="shrink-0 font-mono text-[9px]">
                {receipt.captured ? (receipt.tone === "review" ? "review" : "captured") : "missing"}
              </Badge>
            </div>
            <p className="mt-2 text-[11px] text-muted-foreground">{receipt.detail}</p>
            <div className="mt-2 flex flex-wrap gap-1.5">
              {receipt.signals.slice(0, 4).map((signal) => (
                <Badge key={signal} variant="secondary" className="font-mono text-[9px]">
                  {signal}
                </Badge>
              ))}
            </div>
          </div>
        ))}
      </CardContent>
    </Card>
  );
}

function HarnessFlightRecorderPanel({ records }: { records: HarnessFlightRecord[] }) {
  return (
    <Card className="pc-panel border-admin-border">
      <CardHeader className="pb-3">
        <CardTitle className="text-base">Agent flight recorder</CardTitle>
        <CardDescription>Trace-guided harness diagnosis, layer attribution, and scoped repair evidence.</CardDescription>
      </CardHeader>
      <CardContent className="space-y-3">
        {records.length === 0 ? (
          <p className="text-[12px] text-muted-foreground">No harness trace has been captured for this run yet.</p>
        ) : (
          records.map((record, index) => (
            <div key={`${record.diagnosis.layer}-${index}`} className="rounded border border-admin-border bg-black/10 p-3">
              <div className="flex flex-wrap gap-2">
                {record.badges.map((badge) => (
                  <Badge
                    key={badge}
                    variant={record.diagnosis.severity === "high" ? "destructive" : record.diagnosis.severity === "medium" ? "outline" : "secondary"}
                    className="font-mono text-[10px]"
                  >
                    {badge}
                  </Badge>
                ))}
              </div>
              <p className="mt-2 text-[12px] text-foreground">{record.evidenceSummary}</p>
              <p className="mt-1 text-[12px] text-muted-foreground">{record.diagnosis.suggestedRepair}</p>
            </div>
          ))
        )}
      </CardContent>
    </Card>
  );
}

function WorkflowPlanPanel({ plans }: { plans: CompanyWorkflowPlan[] }) {
  return (
    <Card className="pc-panel border-admin-border">
      <CardHeader className="pb-3">
        <CardTitle className="text-base">Workflow plan</CardTitle>
        <CardDescription>Deterministic phases and specialist subagent steps compiled from routine templates.</CardDescription>
      </CardHeader>
      <CardContent className="space-y-3">
        {plans.length === 0 ? (
          <p className="text-[12px] text-muted-foreground">No workflow plan has been attached to this run yet.</p>
        ) : (
          plans.map((plan) => (
            <div key={plan.routineId} className="rounded border border-admin-border bg-black/10 p-3">
              <div className="flex flex-wrap gap-2">
                <Badge variant="outline" className="font-mono text-[10px]">{plan.schedule}</Badge>
                <Badge variant="secondary" className="font-mono text-[10px]">{plan.coalesceKey}</Badge>
                <Badge variant="secondary" className="font-mono text-[10px]">{plan.budget.maxSubagents} subagents</Badge>
              </div>
              <p className="mt-2 text-sm text-foreground">{plan.title}</p>
              <div className="mt-2 space-y-2">
                {plan.phases.map((phase) => (
                  <div key={phase.id} className="rounded border border-admin-border/70 p-2">
                    <p className="font-mono text-[10px] text-muted-foreground">{phase.mode} · {phase.title}</p>
                    <div className="mt-2 flex flex-wrap gap-2">
                      {phase.steps.map((step) => (
                        <Badge key={step.id} variant="outline" className="font-mono text-[10px]">
                          {step.agent}:{step.outputSchema}
                        </Badge>
                      ))}
                    </div>
                  </div>
                ))}
              </div>
            </div>
          ))
        )}
      </CardContent>
    </Card>
  );
}

export function VerifiedRunTimeline({ runId }: { runId: string }) {
  const qc = useQueryClient();
  const { apiBase, companyId } = useWorkspace();
  const enabled = !!companyId && !!runId;
  const runKey = ["hsm", "verified-run", apiBase, companyId, runId];

  const runQuery = useQuery({
    queryKey: runKey,
    enabled,
    queryFn: async () => {
      const runRes = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/agent-runs/${runId}`));
      const runJson = await runRes.json().catch(() => ({}));
      if (!runRes.ok) throw new Error(String(asObject(runJson)?.error ?? runRes.statusText));

      const eventsRes = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/agent-runs/${runId}/execution-events?limit=500`),
      );
      const eventsJson = await eventsRes.json().catch(() => ({}));
      const run = (asObject(runJson)?.run ?? {}) as AgentRunRecord;
      const events = asArray(asObject(eventsJson)?.events) as RunExecutionEventRecord[];
      return { run, events, verified: buildVerifiedTaskRun(run, events) };
    },
    refetchInterval: 10_000,
  });

  const decideMutation = useMutation({
    mutationFn: async ({ proposalId, decision }: { proposalId: string; decision: "approved" | "rejected" }) => {
      const currentRun = runQuery.data?.run ?? {};
      const meta = asObject(currentRun.meta) ?? {};
      const proposals = asArray(meta.mutation_proposals).map((item) => {
        const proposal = asObject(item);
        if (!proposal) return item;
        const id = typeof proposal.id === "string" ? proposal.id : "";
        return id === proposalId ? { ...proposal, status: decision } : proposal;
      });
      const feedbackRes = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/agent-runs/${runId}/feedback`), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          actor: "operator",
          kind: decision === "approved" ? "praise" : "blocker",
          body: `Mutation firewall decision: ${decision} ${proposalId}`,
        }),
      });
      if (!feedbackRes.ok) throw new Error(`feedback ${feedbackRes.status}`);
      const patchRes = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/agent-runs/${runId}`), {
        method: "PATCH",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          meta: {
            ...meta,
            mutation_proposals: proposals,
            approval_recorded: true,
            approval_record: {
              proposal_id: proposalId,
              decision,
              actor: "operator",
              recorded_at: new Date().toISOString(),
            },
          },
        }),
      });
      if (!patchRes.ok) throw new Error(`patch ${patchRes.status}`);
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: runKey });
    },
  });

  const approveExpensiveRetry = useMutation({
    mutationFn: async () => {
      const currentRun = runQuery.data?.run ?? {};
      const meta = asObject(currentRun.meta) ?? {};
      const feedbackRes = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/agent-runs/${runId}/feedback`), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          actor: "operator",
          kind: "praise",
          body: "Expensive retry gate decision: approved",
        }),
      });
      if (!feedbackRes.ok) throw new Error(`feedback ${feedbackRes.status}`);
      const patchRes = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/agent-runs/${runId}`), {
        method: "PATCH",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          meta: {
            ...meta,
            expensive_retry_required: true,
            expensive_retry_approved: true,
            expensive_retry_gate: {
              ...(asObject(meta.expensive_retry_gate) ?? {}),
              required: true,
              approved: true,
              approved_at: new Date().toISOString(),
              approved_by: "operator",
            },
          },
        }),
      });
      if (!patchRes.ok) throw new Error(`patch ${patchRes.status}`);
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: runKey });
    },
  });

  if (!companyId) {
    return <p className="pc-page-desc">Select a company to view a verified run.</p>;
  }

  if (runQuery.isLoading) {
    return (
      <div className="space-y-3">
        <Skeleton className="h-28 w-full" />
        <Skeleton className="h-64 w-full" />
      </div>
    );
  }

  if (runQuery.error || !runQuery.data) {
    return (
      <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm">
        {runQuery.error instanceof Error ? runQuery.error.message : "Verified run not found"}
      </div>
    );
  }

  const { verified } = runQuery.data;

  return (
    <div
      className="space-y-4"
      data-testid="verified-run-timeline"
      role="status"
      aria-busy={runQuery.isFetching}
      aria-label="Verified run evidence completeness"
    >
      <Card className="pc-panel border-admin-border">
        <CardHeader className="pb-3">
          <div className="flex flex-wrap items-center gap-2">
            <Badge variant={statusVariant(verified.status)} className="font-mono text-[10px]">
              {verified.status}
            </Badge>
            <Badge variant="outline" className="font-mono text-[10px]">
              run {verified.id.slice(0, 8)}
            </Badge>
          </div>
          <CardTitle className="text-base">Verified task run</CardTitle>
          <CardDescription>{verified.prompt ?? "No captured prompt for this run envelope."}</CardDescription>
        </CardHeader>
        <CardContent className="grid gap-3 md:grid-cols-2 xl:grid-cols-5">
          <div className="rounded border border-admin-border bg-black/10 p-3">
            <p className="font-mono text-[10px] uppercase text-muted-foreground">Final summary</p>
            <p className="mt-2 text-sm text-foreground">{verified.finalSummary ?? "Missing final summary"}</p>
          </div>
          <div className="rounded border border-admin-border bg-black/10 p-3">
            <p className="font-mono text-[10px] uppercase text-muted-foreground">Failure reason</p>
            <p className="mt-2 text-sm text-foreground">{verified.failureReason ?? "No failure recorded"}</p>
          </div>
          <div className="rounded border border-admin-border bg-black/10 p-3">
            <p className="font-mono text-[10px] uppercase text-muted-foreground">Missing evidence</p>
            <p className="mt-2 text-sm text-foreground">
              {verified.missingEvidence.length === 0 ? "None" : verified.missingEvidence.join(", ")}
            </p>
          </div>
          <ContextBudgetPanel budget={verified.contextBudget} />
          <ProviderCostPanel badges={verified.providerCostBadges} />
        </CardContent>
      </Card>

      <ProofReceiptsPanel receipts={verified.proofReceipts} />

      <div className="grid gap-4 lg:grid-cols-[1fr_360px]">
        <Card className="pc-panel border-admin-border">
          <CardHeader className="pb-3">
            <CardTitle className="text-base">Evidence timeline</CardTitle>
            <CardDescription>Prompt, plan, actions, command output, files, browser proof, failure reason, and final summary.</CardDescription>
          </CardHeader>
          <CardContent className="space-y-2">
            {verified.evidence.map((item) => (
              <EvidenceRow key={item.kind} item={item} />
            ))}
            <div className="mt-4 space-y-2">
              <p className="text-[11px] font-medium text-foreground/80">Command output</p>
              {verified.compressedCommandOutputs.length === 0 ? (
                <p className="text-[12px] text-muted-foreground">No command output has been captured for this run yet.</p>
              ) : (
                verified.compressedCommandOutputs.map((output, index) => (
                  <CommandOutputCard key={`${output.eventSeq ?? index}-${output.command}`} output={output} />
                ))
              )}
            </div>
            <div className="mt-4 space-y-2">
              <p className="text-[11px] font-medium text-foreground/80">Execution events</p>
              {verified.events.length === 0 ? (
                <p className="text-[12px] text-muted-foreground">No execution events are attached to this run yet.</p>
              ) : (
                verified.events.map((event, index) => (
                  <div key={`${event.event_seq ?? index}-${event.event_type}`} className="flex gap-3 rounded border border-admin-border/70 bg-black/10 p-2">
                    <Clock3 className="mt-0.5 size-3.5 shrink-0 text-muted-foreground" aria-hidden />
                    <div className="min-w-0 font-mono text-[10px]">
                      <p className="text-foreground">{event.event_type ?? "event"}</p>
                      <p className="text-muted-foreground">
                        seq {event.event_seq ?? index + 1}
                        {event.tool_name ? ` · ${event.tool_name}` : ""}
                        {event.error_code ? ` · ${event.error_code}` : ""}
                      </p>
                    </div>
                  </div>
                ))
              )}
            </div>
          </CardContent>
        </Card>

        <div className="space-y-4">
          <Card className="pc-panel border-admin-border">
            <CardHeader className="pb-3">
              <CardTitle className="flex items-center gap-2 text-base">
                <FileText className="size-4" aria-hidden />
                Why this is trustworthy
              </CardTitle>
            </CardHeader>
            <CardContent className="space-y-2">
              {verified.whyTrustworthy.length === 0 ? (
                <div className="flex gap-2 rounded border border-amber-400/30 bg-amber-400/5 p-3 text-[12px] text-amber-100">
                  <AlertTriangle className="mt-0.5 size-4 shrink-0" aria-hidden />
                  Required evidence is missing. Treat this run as unverified until the envelope is complete.
                </div>
              ) : (
                verified.whyTrustworthy.map((reason) => (
                  <div key={reason} className="flex gap-2 text-[12px] text-muted-foreground">
                    <CheckCircle2 className="mt-0.5 size-3.5 shrink-0 text-emerald-400" aria-hidden />
                    <span>{reason}</span>
                  </div>
                ))
              )}
            </CardContent>
          </Card>

          <HarnessFlightRecorderPanel records={verified.harnessFlightRecords} />
          <WorkflowPlanPanel plans={verified.workflowPlans} />

          <Card className="pc-panel border-admin-border">
            <CardHeader className="pb-3">
              <CardTitle className="text-base">Expensive retry gate</CardTitle>
              <CardDescription>Costly retries require a human approval record before another provider attempt.</CardDescription>
            </CardHeader>
            <CardContent className="space-y-3">
              <div className="flex flex-wrap items-center gap-2">
                <Badge variant={verified.expensiveRetryGate.required ? "outline" : "secondary"} className="font-mono text-[10px]">
                  {verified.expensiveRetryGate.required ? "Human approval required" : "No gate active"}
                </Badge>
                {verified.expensiveRetryGate.approved ? (
                  <Badge variant="default" className="font-mono text-[10px]">
                    approved
                  </Badge>
                ) : null}
              </div>
              <p className="text-[12px] text-muted-foreground">{verified.expensiveRetryGate.reason}</p>
              {verified.expensiveRetryGate.required && !verified.expensiveRetryGate.approved ? (
                <Button
                  size="sm"
                  className="h-8 text-xs"
                  disabled={approveExpensiveRetry.isPending}
                  onClick={() => approveExpensiveRetry.mutate()}
                >
                  Approve expensive retry
                </Button>
              ) : null}
              {approveExpensiveRetry.error ? (
                <p className="text-[12px] text-destructive">
                  {approveExpensiveRetry.error instanceof Error ? approveExpensiveRetry.error.message : "Approval failed"}
                </p>
              ) : null}
            </CardContent>
          </Card>

          <Card className="pc-panel border-admin-border">
            <CardHeader className="pb-3">
              <CardTitle className="text-base">Mutation firewall</CardTitle>
              <CardDescription>Proposed changes stay proposals until an operator approval record is attached.</CardDescription>
            </CardHeader>
            <CardContent className="space-y-2">
              {verified.mutationProposals.length === 0 ? (
                <p className="text-[12px] text-muted-foreground">No mutation proposals are attached to this run.</p>
              ) : (
                verified.mutationProposals.map((proposal) => (
                  <MutationCard
                    key={proposal.id}
                    proposal={proposal}
                    busy={decideMutation.isPending}
                    onDecide={(decision) => decideMutation.mutate({ proposalId: proposal.id, decision })}
                  />
                ))
              )}
              {decideMutation.error ? (
                <p className="text-[12px] text-destructive">
                  {decideMutation.error instanceof Error ? decideMutation.error.message : "Decision failed"}
                </p>
              ) : null}
            </CardContent>
          </Card>
        </div>
      </div>
    </div>
  );
}
