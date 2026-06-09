import { asArray, asObject, type AgentRunRecord } from "@/app/lib/runtime-contract";
import { RunOutputCompressor, type CompressedRunOutput } from "@/app/lib/run-output-compressor";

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

export type RunExecutionEventRecord = {
  event_seq?: number;
  event_type?: string;
  phase?: string | null;
  tool_name?: string | null;
  error_code?: string | null;
  payload?: Record<string, unknown> | null;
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

  const whyTrustworthy = [
    evidence.find((item) => item.kind === "plan")?.present ? "A structured plan or turn-plan event is attached." : null,
    evidence.find((item) => item.kind === "actions")?.present ? "Execution actions are visible in the timeline." : null,
    evidence.find((item) => item.kind === "files_touched")?.present ? "Touched files are listed as run artifacts." : null,
    evidence.find((item) => item.kind === "browser_proof")?.present ? "Browser proof is linked to the run." : null,
    compressedCommandOutputs.length > 0 ? "Raw command output is retained while compact output is shown in the timeline." : null,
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
    events,
  };
}
