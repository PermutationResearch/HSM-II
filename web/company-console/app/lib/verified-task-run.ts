import { asArray, asObject, type AgentRunRecord } from "@/app/lib/runtime-contract";
import { RunOutputCompressor, type CompressedRunOutput } from "@/app/lib/run-output-compressor";
import type { CompanyWorkflowPlan } from "@/app/lib/agent-loop-routines";
import { buildHarnessFlightRecord, type HarnessFlightRecord, type HarnessTrace } from "@/app/lib/harness-repair";

export type { CompressedRunOutput };

export type VerifiedRunStatus =
  | "queued"
  | "running"
  | "blocked"
  | "needs_approval"
  | "succeeded"
  | "failed";

export type VerifiedEvidenceKind =
  | "prompt"
  | "plan"
  | "actions"
  | "command_output"
  | "files_touched"
  | "browser_proof"
  | "harness_trace"
  | "workflow_plan"
  | "failure_reason"
  | "final_summary"
  | "approval_record";

export type VerifiedEvidenceItem = {
  kind: VerifiedEvidenceKind;
  label: string;
  present: boolean;
  detail?: string;
};

export type VerifiedMutationProposal = {
  id: string;
  title: string;
  status: "pending_approval" | "approved" | "rejected" | "applied";
  risk: "low" | "medium" | "high" | "critical";
  summary: string;
};

export type VerifiedContextBudget = {
  maxContextChars: number | null;
  usedContextChars: number | null;
  maxToolCalls: number | null;
  usedToolCalls: number;
  maxEvidenceItems: number | null;
  usedEvidenceItems: number | null;
  estimatedTokens: number | null;
  exceeded: boolean;
  summary: string;
};

export type ProviderCostBadge = {
  kind: "provider" | "model" | "tokens" | "cost";
  label: string;
  value: string;
  status: "ok" | "warning" | "unknown";
};

export type ProofReceiptId =
  | "memory_used"
  | "context_used"
  | "tools_called"
  | "policy_decision"
  | "reputation_decision"
  | "evidence_produced"
  | "beads_tasks_created"
  | "learning_saved";

export type ProofReceipt = {
  id: ProofReceiptId;
  label: string;
  captured: boolean;
  detail: string;
  signals: string[];
  tone: "ok" | "review" | "missing";
};

export type RunExecutionEventRecord = {
  event_seq?: number;
  event_type?: string;
  phase?: string | null;
  tool_name?: string | null;
  error_code?: string | null;
  payload?: Record<string, unknown> | null;
  // Wire fields the API has always returned (see ListedRunExecutionEventRow in
  // src/company_os/run_execution_events.rs) but the console never declared.
  // The time-proportional run view (hsm-airflow-primitives-nwy.4) needs them.
  ts?: string | null;
  lane?: string | null;
  backend?: string | null;
  model?: string | null;
  duration_ms?: number | null;
};

export type VerifiedTaskRun = {
  id: string;
  status: VerifiedRunStatus;
  prompt: string | null;
  finalSummary: string | null;
  failureReason: string | null;
  whyTrustworthy: string[];
  missingEvidence: VerifiedEvidenceKind[];
  evidence: VerifiedEvidenceItem[];
  mutationProposals: VerifiedMutationProposal[];
  compressedCommandOutputs: CompressedRunOutput[];
  expensiveRetryGate: {
    required: boolean;
    approved: boolean;
    reason: string;
  };
  contextBudget: VerifiedContextBudget;
  providerCostBadges: ProviderCostBadge[];
  proofReceipts: ProofReceipt[];
  harnessFlightRecords: HarnessFlightRecord[];
  workflowPlans: CompanyWorkflowPlan[];
  events: RunExecutionEventRecord[];
};

const REQUIRED_EVIDENCE: VerifiedEvidenceKind[] = [
  "prompt",
  "plan",
  "actions",
  "command_output",
  "files_touched",
  "browser_proof",
  "final_summary",
];

function text(value: unknown): string | null {
  return typeof value === "string" && value.trim() ? value.trim() : null;
}

function numberValue(value: unknown): number | null {
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value === "string" && value.trim() && Number.isFinite(Number(value))) return Number(value);
  return null;
}

function truthy(value: unknown): boolean {
  return value === true || value === "true";
}

function eventPayloads(events: RunExecutionEventRecord[]): Record<string, unknown>[] {
  return events.map((event) => asObject(event.payload) ?? {});
}

function hasEvent(events: RunExecutionEventRecord[], pattern: RegExp): boolean {
  return events.some((event) => pattern.test(String(event.event_type ?? "")) || pattern.test(String(event.phase ?? "")));
}

function hasPayloadKey(payloads: Record<string, unknown>[], key: string): boolean {
  return payloads.some((payload) => payload[key] != null);
}

function hasAnyPayloadKey(payloads: Record<string, unknown>[], keys: string[]): boolean {
  return payloads.some((payload) => keys.some((key) => payload[key] != null));
}

function hasAnyObjectKey(obj: Record<string, unknown> | null | undefined, keys: string[]): boolean {
  return !!obj && keys.some((key) => obj[key] != null);
}

function uniqueNonEmpty(values: Array<string | null | undefined>, limit = 4): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const value of values) {
    const clean = text(value);
    if (!clean || seen.has(clean)) continue;
    seen.add(clean);
    out.push(clean);
    if (out.length >= limit) break;
  }
  return out;
}

function eventCount(events: RunExecutionEventRecord[], pattern: RegExp): number {
  return events.filter((event) => pattern.test(String(event.event_type ?? "")) || pattern.test(String(event.phase ?? ""))).length;
}

function payloadCount(payloads: Record<string, unknown>[], keys: string[]): number {
  return payloads.filter((payload) => keys.some((key) => payload[key] != null)).length;
}

function toolNamesFromEvents(events: RunExecutionEventRecord[], limit = 5): string[] {
  return uniqueNonEmpty(
    events.map((event) => text(event.tool_name)),
    limit,
  );
}

function statusFromRun(run: AgentRunRecord, meta: Record<string, unknown>): VerifiedRunStatus {
  const explicit = text(meta.verified_run_status);
  if (
    explicit === "queued" ||
    explicit === "running" ||
    explicit === "blocked" ||
    explicit === "needs_approval" ||
    explicit === "succeeded" ||
    explicit === "failed"
  ) {
    return explicit;
  }
  const loop = text(meta.loop_state);
  if (loop === "waiting_approval" || loop === "paused_approval") return "needs_approval";
  if (loop === "paused_auth" || loop === "waiting_elicitation") return "blocked";
  if (run.status === "success") return "succeeded";
  if (run.status === "error" || run.status === "cancelled") return "failed";
  if (run.status === "waiting") return "blocked";
  if (run.status === "running") return "running";
  return "queued";
}

function mutationProposalsFromMeta(meta: Record<string, unknown>): VerifiedMutationProposal[] {
  const proposals = asArray(meta.mutation_proposals);
  return proposals.flatMap((item, index) => {
    const proposal = asObject(item);
    if (!proposal) return [];
    const title = text(proposal.title) ?? text(proposal.path) ?? `Proposed mutation ${index + 1}`;
    return [
      {
        id: text(proposal.id) ?? `mutation-${index + 1}`,
        title,
        status:
          proposal.status === "approved" ||
          proposal.status === "rejected" ||
          proposal.status === "applied"
            ? proposal.status
            : "pending_approval",
        risk:
          proposal.risk === "low" ||
          proposal.risk === "high" ||
          proposal.risk === "critical"
            ? proposal.risk
            : "medium",
        summary: text(proposal.summary) ?? "This change is proposed only; approval is required before apply/promote.",
      },
    ];
  });
}

function firstNumber(...values: unknown[]): number | null {
  for (const value of values) {
    const parsed = numberValue(value);
    if (parsed != null) return parsed;
  }
  return null;
}

function firstText(...values: unknown[]): string | null {
  for (const value of values) {
    const parsed = text(value);
    if (parsed) return parsed;
  }
  return null;
}

function tokenCountFromPayloads(payloads: Record<string, unknown>[]): number | null {
  for (const payload of payloads) {
    const usage = asObject(payload.usage) ?? asObject(payload.token_usage);
    const total = firstNumber(payload.total_tokens, usage?.total_tokens, usage?.totalTokens);
    if (total != null) return total;
  }
  return null;
}

function buildContextBudget(
  turnPlan: Record<string, unknown> | null | undefined,
  grade: Record<string, unknown> | null | undefined,
  events: RunExecutionEventRecord[],
  payloads: Record<string, unknown>[],
): VerifiedContextBudget {
  const budget = asObject(turnPlan?.context_budget) ?? {};
  const maxContextChars = firstNumber(budget.maxContextChars, budget.max_context_chars, budget.context_chars);
  const usedContextChars = firstNumber(budget.usedContextChars, budget.used_context_chars, budget.context_used_chars);
  const maxToolCalls = firstNumber(budget.maxToolCalls, budget.max_tool_calls);
  const maxEvidenceItems = firstNumber(budget.maxEvidenceItems, budget.max_evidence_items);
  const usedEvidenceItems = firstNumber(grade?.evidence_items, budget.usedEvidenceItems, budget.used_evidence_items);
  const estimatedTokens = firstNumber(
    budget.estimatedTokens,
    budget.estimated_tokens,
    turnPlan?.estimated_tokens,
    tokenCountFromPayloads(payloads),
  );
  const exceeded =
    (maxContextChars != null && usedContextChars != null && usedContextChars > maxContextChars) ||
    (maxToolCalls != null && events.length > maxToolCalls) ||
    (maxEvidenceItems != null && usedEvidenceItems != null && usedEvidenceItems > maxEvidenceItems);
  const summary = exceeded
    ? "budget exceeded"
    : maxContextChars != null || maxToolCalls != null || maxEvidenceItems != null
      ? "within budget"
      : "budget not recorded";

  return {
    maxContextChars,
    usedContextChars,
    maxToolCalls,
    usedToolCalls: events.length,
    maxEvidenceItems,
    usedEvidenceItems,
    estimatedTokens,
    exceeded,
    summary,
  };
}

function buildProviderCostBadges(
  run: AgentRunRecord,
  meta: Record<string, unknown>,
  turnPlan: Record<string, unknown> | null | undefined,
  payloads: Record<string, unknown>[],
): ProviderCostBadge[] {
  const usage = asObject(meta.token_usage) ?? asObject(meta.usage) ?? {};
  const provider = firstText(meta.provider, meta.llm_provider, turnPlan?.provider, payloads[0]?.provider);
  const model = firstText(meta.model, meta.llm_model, turnPlan?.model, payloads[0]?.model);
  const actualTokens = firstNumber(
    meta.actual_tokens,
    meta.total_tokens,
    usage.total_tokens,
    usage.totalTokens,
    tokenCountFromPayloads(payloads),
  );
  const actualCostUsd = firstNumber(
    meta.actual_cost_usd,
    meta.cost_usd,
    meta.estimated_cost_usd,
    usage.cost_usd,
    payloads[0]?.cost_usd,
  );

  return [
    {
      kind: "provider",
      label: "provider",
      value: provider ?? "provider n/a",
      status: provider ? "ok" : "unknown",
    },
    {
      kind: "model",
      label: "model",
      value: model ?? "model n/a",
      status: model ? "ok" : "unknown",
    },
    {
      kind: "tokens",
      label: "tokens",
      value: actualTokens != null ? `${Math.round(actualTokens)} tokens` : "tokens n/a",
      status: actualTokens != null ? "ok" : "unknown",
    },
    {
      kind: "cost",
      label: "cost",
      value: actualCostUsd != null ? `$${actualCostUsd.toFixed(4)}` : "cost n/a",
      status: actualCostUsd != null ? "ok" : run.status === "running" ? "warning" : "unknown",
    },
  ];
}

function isHarnessTrace(value: unknown): value is HarnessTrace {
  const object = asObject(value);
  return (
    !!object &&
    typeof object.promptMode === "string" &&
    typeof object.channel === "string" &&
    Array.isArray(object.toolEvents) &&
    typeof object.approvalState === "string" &&
    Array.isArray(object.validatorFailures) &&
    typeof object.repairAttempts === "number" &&
    typeof object.finalOutcome === "string"
  );
}

function harnessFlightRecordsFromEvents(events: RunExecutionEventRecord[]): HarnessFlightRecord[] {
  return events.flatMap((event) => {
    if (event.event_type !== "harness_trace") return [];
    const payload = asObject(event.payload);
    const trace = payload?.harness_trace;
    if (!isHarnessTrace(trace)) return [];
    return [buildHarnessFlightRecord(trace)];
  });
}

function isCompanyWorkflowPlan(value: unknown): value is CompanyWorkflowPlan {
  const object = asObject(value);
  return (
    !!object &&
    object.schema === "company_os.company_workflow_plan.v1" &&
    typeof object.routineId === "string" &&
    typeof object.title === "string" &&
    Array.isArray(object.phases)
  );
}

function workflowPlansFromEvents(events: RunExecutionEventRecord[]): CompanyWorkflowPlan[] {
  return events.flatMap((event) => {
    if (event.event_type !== "company_workflow_plan") return [];
    const payload = asObject(event.payload);
    const plan = payload?.workflow_plan;
    if (!isCompanyWorkflowPlan(plan)) return [];
    return [plan];
  });
}

function buildProofReceipts(params: {
  run: AgentRunRecord;
  meta: Record<string, unknown>;
  payloads: Record<string, unknown>[];
  events: RunExecutionEventRecord[];
  turnPlan: Record<string, unknown> | null;
  grade: Record<string, unknown> | null;
  artifacts: Record<string, unknown> | null;
  evidence: VerifiedEvidenceItem[];
  contextBudget: VerifiedContextBudget;
  expensiveRetryGate: { required: boolean; approved: boolean; reason: string };
  mutationProposals: VerifiedMutationProposal[];
}): ProofReceipt[] {
  const {
    run,
    meta,
    payloads,
    events,
    turnPlan,
    grade,
    artifacts,
    evidence,
    contextBudget,
    expensiveRetryGate,
    mutationProposals,
  } = params;

  const toolNames = toolNamesFromEvents(events);
  const evidencePresent = evidence.filter((item) => item.present).length;
  const contextSignals = [
    Object.keys(turnPlan ?? {}).length > 0 ? `turn plan: ${text(turnPlan?.work_mode) ?? "recorded"}` : null,
    contextBudget.maxContextChars != null || contextBudget.estimatedTokens != null ? contextBudget.summary : null,
    hasEvent(events, /notebook_sources/i) || hasAnyPayloadKey(payloads, ["notebook_sources", "notebook_context"])
      ? "notebook sources"
      : null,
    hasEvent(events, /reference_atlas_context/i) || hasAnyPayloadKey(payloads, ["reference_atlas_context", "reference_atlas_item_count"])
      ? "ReferenceAtlas"
      : null,
  ];

  const memorySignals = [
    hasAnyObjectKey(meta, ["memory_context", "memory_sources", "context_notes", "shared_memory", "personal_memory"])
      ? "memory metadata"
      : null,
    eventCount(events, /memory|notebook/i) > 0 ? `${eventCount(events, /memory|notebook/i)} memory/context event(s)` : null,
    payloadCount(payloads, ["memory", "memory_context", "memory_sources", "context_notes"]) > 0 ? "memory payload" : null,
    toolNames.some((name) => /memory/i.test(name)) ? "memory tool call" : null,
  ];

  const policySignals = [
    truthy(meta.needs_human) ? "human gate requested" : null,
    truthy(meta.approval_recorded) ? "approval recorded" : null,
    expensiveRetryGate.required ? `retry gate: ${expensiveRetryGate.approved ? "approved" : "pending"}` : null,
    mutationProposals.length > 0 ? `${mutationProposals.length} mutation proposal(s)` : null,
    eventCount(events, /approval|policy|permission|deontic|seb|gate/i) > 0
      ? `${eventCount(events, /approval|policy|permission|deontic|seb|gate/i)} policy event(s)`
      : null,
  ];

  const reputationSignals = [
    hasAnyObjectKey(meta, ["reputation_score", "reputation", "reputation_observation", "reputation_verdict"])
      ? `score ${text(meta.reputation_score) ?? "recorded"}`
      : null,
    hasAnyPayloadKey(payloads, ["reputation_score", "reputation", "reputation_observation", "reputation_verdict"])
      ? "reputation payload"
      : null,
    eventCount(events, /reputation/i) > 0 ? `${eventCount(events, /reputation/i)} reputation event(s)` : null,
  ];

  const beadSignals = [
    run.task_id ? `task ${String(run.task_id).slice(0, 8)}` : null,
    hasAnyObjectKey(meta, ["task_id", "created_task_id", "bead_id", "beads", "created_beads", "task_ledger"])
      ? "task/bead metadata"
      : null,
    eventCount(events, /task|bead|ledger/i) > 0 ? `${eventCount(events, /task|bead|ledger/i)} task-ledger event(s)` : null,
    payloadCount(payloads, ["task_id", "bead_id", "beads", "created_tasks", "task_ledger"]) > 0 ? "task-ledger payload" : null,
  ];

  const learningSignals = [
    hasAnyObjectKey(meta, ["learning_saved", "learning_extraction", "correction_detection", "corrections", "promotion_gate"])
      ? "learning metadata"
      : null,
    eventCount(events, /learning|correction|promotion|memory_append|memory_add/i) > 0
      ? `${eventCount(events, /learning|correction|promotion|memory_append|memory_add/i)} learning event(s)`
      : null,
    toolNames.some((name) => /company_memory_add|memory_checkpoint|learning/i.test(name)) ? "learning/memory tool" : null,
  ];

  const evidenceSignals = [
    evidencePresent > 0 ? `${evidencePresent}/${evidence.length} evidence checks` : null,
    artifacts && Object.keys(artifacts).length > 0 ? "run artifacts" : null,
    grade && Object.keys(grade).length > 0 ? "artifact grade" : null,
  ];

  const receipts: ProofReceipt[] = [
    {
      id: "memory_used",
      label: "Memory used",
      captured: uniqueNonEmpty(memorySignals).length > 0,
      detail: "Company, task, or retrieval memory was included in the run envelope.",
      signals: uniqueNonEmpty(memorySignals),
      tone: uniqueNonEmpty(memorySignals).length > 0 ? "ok" : "missing",
    },
    {
      id: "context_used",
      label: "Context used",
      captured: uniqueNonEmpty(contextSignals).length > 0,
      detail: "Turn plan, context budget, notebook sources, or ReferenceAtlas context was recorded.",
      signals: uniqueNonEmpty(contextSignals),
      tone: uniqueNonEmpty(contextSignals).length > 0 ? "ok" : "missing",
    },
    {
      id: "tools_called",
      label: "Tools called",
      captured: toolNames.length > 0 || events.length > 0,
      detail: toolNames.length > 0 ? toolNames.join(", ") : "Execution events exist, but tool names were not recorded.",
      signals: toolNames.length > 0 ? toolNames : events.length > 0 ? [`${events.length} execution event(s)`] : [],
      tone: toolNames.length > 0 || events.length > 0 ? "ok" : "missing",
    },
    {
      id: "policy_decision",
      label: "Policy decision",
      captured: uniqueNonEmpty(policySignals).length > 0,
      detail: "Approval, permission, mutation, or human-gate state was recorded.",
      signals: uniqueNonEmpty(policySignals),
      tone: uniqueNonEmpty(policySignals).length > 0 ? (expensiveRetryGate.required || mutationProposals.length > 0 ? "review" : "ok") : "missing",
    },
    {
      id: "reputation_decision",
      label: "Reputation decision",
      captured: uniqueNonEmpty(reputationSignals).length > 0,
      detail: "Reputation score or advisory routing was attached to the run.",
      signals: uniqueNonEmpty(reputationSignals),
      tone: uniqueNonEmpty(reputationSignals).length > 0 ? "ok" : "missing",
    },
    {
      id: "evidence_produced",
      label: "Evidence produced",
      captured: uniqueNonEmpty(evidenceSignals).length > 0,
      detail: "Evidence checks, artifacts, or grading data were captured.",
      signals: uniqueNonEmpty(evidenceSignals),
      tone: evidencePresent === evidence.length ? "ok" : uniqueNonEmpty(evidenceSignals).length > 0 ? "review" : "missing",
    },
    {
      id: "beads_tasks_created",
      label: "Beads/tasks created",
      captured: uniqueNonEmpty(beadSignals).length > 0,
      detail: "Task ledger or Beads linkage was recorded for this run.",
      signals: uniqueNonEmpty(beadSignals),
      tone: uniqueNonEmpty(beadSignals).length > 0 ? "ok" : "missing",
    },
    {
      id: "learning_saved",
      label: "Learning saved",
      captured: uniqueNonEmpty(learningSignals).length > 0,
      detail: "Correction, memory write, or promotion-learning signal was recorded.",
      signals: uniqueNonEmpty(learningSignals),
      tone: uniqueNonEmpty(learningSignals).length > 0 ? "ok" : "missing",
    },
  ];

  return receipts.map((receipt) => ({
    ...receipt,
    signals: receipt.signals.length > 0 ? receipt.signals : ["not recorded yet"],
  }));
}

export function buildVerifiedTaskRun(
  run: AgentRunRecord,
  events: RunExecutionEventRecord[] = [],
): VerifiedTaskRun {
  const meta = asObject(run.meta) ?? {};
  const payloads = eventPayloads(events);
  const artifacts = asObject(meta.run_artifacts);
  const touchedFiles = asArray(artifacts?.touched_files);
  const browserProof = asObject(meta.browser_proof);
  const turnPlan = asObject(meta.turn_plan);
  const grade = asObject(meta.artifact_grade);
  const prompt = text(meta.prompt) ?? text(meta.operator_prompt) ?? text(turnPlan?.operator_intent);
  const finalSummary = text(run.summary) ?? text(meta.final_summary);
  const failureReason =
    text(meta.failure_reason) ??
    text(grade?.reason) ??
    (run.status === "error" ? finalSummary ?? "Run failed without a structured failure reason." : null);
  const mutationProposals = mutationProposalsFromMeta(meta);
  const pendingMutation = mutationProposals.some((proposal) => proposal.status === "pending_approval");
  const compressedCommandOutputs = RunOutputCompressor.fromEvents(events);
  const contextBudget = buildContextBudget(turnPlan, grade, events, payloads);
  const providerCostBadges = buildProviderCostBadges(run, meta, turnPlan, payloads);
  const harnessFlightRecords = harnessFlightRecordsFromEvents(events);
  const workflowPlans = workflowPlansFromEvents(events);
  const expensiveRetryMeta = asObject(meta.expensive_retry_gate);
  const expensiveRetryGate = {
    required: truthy(expensiveRetryMeta?.required) || truthy(meta.expensive_retry_required),
    approved: truthy(expensiveRetryMeta?.approved) || truthy(meta.expensive_retry_approved),
    reason:
      text(expensiveRetryMeta?.reason) ??
      text(meta.expensive_retry_reason) ??
      "Human approval required before an expensive retry.",
  };

  const evidence: VerifiedEvidenceItem[] = [
    {
      kind: "prompt",
      label: "Prompt",
      present: !!prompt,
      detail: prompt ?? "No prompt or operator intent captured.",
    },
    {
      kind: "plan",
      label: "Plan",
      present: Object.keys(turnPlan ?? {}).length > 0 || hasEvent(events, /turn_plan|plan/i),
      detail: text(turnPlan?.work_mode) ?? "No structured turn plan recorded.",
    },
    {
      kind: "actions",
      label: "Actions",
      present: events.length > 0,
      detail: events.length > 0 ? `${events.length} execution event${events.length === 1 ? "" : "s"}` : "No execution events recorded.",
    },
    {
      kind: "command_output",
      label: "Command output",
      present: hasPayloadKey(payloads, "stdout") || hasPayloadKey(payloads, "stderr") || hasEvent(events, /command|tool/i),
      detail: "Terminal or tool output evidence.",
    },
    {
      kind: "files_touched",
      label: "Files touched",
      present: touchedFiles.length > 0,
      detail: touchedFiles.length > 0 ? `${touchedFiles.length} file artifact${touchedFiles.length === 1 ? "" : "s"}` : "No file artifacts captured.",
    },
    {
      kind: "browser_proof",
      label: "Browser proof",
      present: truthy(browserProof?.passed) || hasPayloadKey(payloads, "browser_proof"),
      detail: text(browserProof?.route) ?? "No browser marker linked to this run.",
    },
    {
      kind: "harness_trace",
      label: "Harness trace",
      present: harnessFlightRecords.length > 0,
      detail:
        harnessFlightRecords.length > 0
          ? `${harnessFlightRecords.length} flight record${harnessFlightRecords.length === 1 ? "" : "s"} with layer attribution.`
          : "No harness flight recorder event captured.",
    },
    {
      kind: "workflow_plan",
      label: "Workflow plan",
      present: workflowPlans.length > 0,
      detail:
        workflowPlans.length > 0
          ? `${workflowPlans.length} deterministic workflow plan${workflowPlans.length === 1 ? "" : "s"} attached.`
          : "No deterministic workflow plan captured.",
    },
    {
      kind: "failure_reason",
      label: "Failure reason",
      present: !!failureReason || run.status !== "error",
      detail: failureReason ?? "No failure reason needed for this status.",
    },
    {
      kind: "final_summary",
      label: "Final summary",
      present: !!finalSummary,
      detail: finalSummary ?? "No final summary captured.",
    },
    {
      kind: "approval_record",
      label: "Approval record",
      present: truthy(meta.approval_recorded) || mutationProposals.some((proposal) => proposal.status !== "pending_approval"),
      detail: pendingMutation ? "Mutation proposal is waiting for operator approval." : "No pending mutation approval.",
    },
  ];

  const requiredKinds = pendingMutation ? [...REQUIRED_EVIDENCE, "approval_record" as const] : REQUIRED_EVIDENCE;
  const missingEvidence = evidence
    .filter((item) => requiredKinds.includes(item.kind) && !item.present)
    .map((item) => item.kind);
  const proofReceipts = buildProofReceipts({
    run,
    meta,
    payloads,
    events,
    turnPlan,
    grade,
    artifacts,
    evidence,
    contextBudget,
    expensiveRetryGate,
    mutationProposals,
  });

  const whyTrustworthy = [
    evidence.find((item) => item.kind === "plan")?.present ? "A structured plan or turn-plan event is attached." : null,
    evidence.find((item) => item.kind === "actions")?.present ? "Execution actions are visible in the timeline." : null,
    evidence.find((item) => item.kind === "files_touched")?.present ? "Touched files are listed as run artifacts." : null,
    evidence.find((item) => item.kind === "browser_proof")?.present ? "Browser proof is linked to the run." : null,
    compressedCommandOutputs.length > 0 ? "Raw command output is retained while compact output is shown in the timeline." : null,
    harnessFlightRecords.length > 0 ? "Harness flight recorder diagnosis is attached to the run timeline." : null,
    workflowPlans.length > 0 ? "Deterministic workflow phases and specialist steps are attached." : null,
    contextBudget.summary === "within budget" ? "Context budget is recorded and within limits." : null,
    expensiveRetryGate.required && !expensiveRetryGate.approved ? "Expensive retry gate is active: human approval is required." : null,
    pendingMutation ? "Mutation firewall is active: proposed changes require approval before apply/promote." : null,
    missingEvidence.length === 0 ? "No required evidence is missing for this run envelope." : null,
  ].filter((item): item is string => !!item);

  return {
    id: run.id ?? "unknown-run",
    status: pendingMutation ? "needs_approval" : statusFromRun(run, meta),
    prompt,
    finalSummary,
    failureReason,
    whyTrustworthy,
    missingEvidence,
    evidence,
    mutationProposals,
    compressedCommandOutputs,
    expensiveRetryGate,
    contextBudget,
    providerCostBadges,
    proofReceipts,
    harnessFlightRecords,
    workflowPlans,
    events,
  };
}
