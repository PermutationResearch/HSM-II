import { companyOsUrl } from "@/app/lib/company-api-url";
import type { RunTimelineEventInput } from "@/app/lib/run-timeline-model";
import { isJsonValue, isRecordValue, isStringValue } from "@/app/lib/json-value";
import type { JsonObject, JsonValue } from "@/app/lib/json-value";

export { decisionCardView, evidenceLabel, frameForSelection, partialStoryWindows, resolveStoryEvidence } from "@/app/lib/run-story-model";

type FetchLike = typeof fetch;
type RunStoryRequestHeaders = {
  "content-type": string;
  "x-hsm-principal-token"?: string;
};

export const OPERATOR_VOCABULARY_SCHEMA = "hsm.company_os.operator_vocabulary.v1" as const;

export type OperatorDisposition = "read_only" | "governed" | "preview_only" | "unsupported";

export type OperatorVerbContract = {
  verb: string;
  disposition: OperatorDisposition;
  authority: string;
  evidence: string;
  reason: string;
};

export type OperatorVocabulary = {
  schema: typeof OPERATOR_VOCABULARY_SCHEMA;
  version: 1;
  verbs: OperatorVerbContract[];
};

export type RunStoryEvidenceRef = {
  kind: string;
  id: string;
  event_seq?: number;
  digest?: string;
};

export type DecisionEvidenceFactor = {
  name: string;
  observed_value: number;
  coefficient: number;
  contribution: number;
};

export type DecisionEvidenceCandidate = {
  action: string;
  eligible: boolean;
  raw_score: number;
  probability?: number;
  bias: number;
  factors: DecisionEvidenceFactor[];
};

export type RunStoryDecisionCard = {
  schema: "hsm.company_os.run_story.decision_card.v1";
  id: string;
  family: string;
  decided_at: string;
  status: {
    state: "available" | "not_applicable" | "invalid" | "legacy_unavailable";
    reason_code: string;
    field?: string;
  };
  chosen_action: string;
  effective_action: string;
  confidence: number;
  evidence: {
    schema_version: "hsm.company_os.decision_evidence.v1";
    numeric_tolerance_version: string;
    decision_id: string;
    company_id: string;
    task_id: string | null;
    run_id: string | null;
    trace_id: string | null;
    decided_at: string;
    decision_family: string;
    chosen_action: string;
    effective_action: string;
    candidates: DecisionEvidenceCandidate[];
    fallback?: {
      reason_codes: string[];
      requested_action: string;
      effective_action: string;
    };
    policy_digest: string;
    input_digest: string;
    evidence_refs: RunStoryEvidenceRef[];
  } | null;
  evidence_refs: RunStoryEvidenceRef[];
  source: {
    kind: "trace_router_decision";
    id: string;
    projection: "authoritative_row";
  };
};

export type RunStoryWindow = {
  returned: number;
  limit: number;
  total: number;
  complete: boolean;
  truncated: boolean;
  page_limit: number;
  observed_count: number;
  authoritative_total: number;
};

export type RunStoryClaimCheck = {
  code: string;
  statement: string;
  status: "supported" | "contradicted" | "unverified";
  reason_code: string;
  evidence_refs: RunStoryEvidenceRef[];
};

export type RunStoryLegalAction = {
  id: string;
  label: string;
  method: "POST" | "PATCH" | null;
  endpoint: string | null;
  requires_authorization: boolean;
  evidence_refs: RunStoryEvidenceRef[];
};

export type RunStoryFrame = {
  id: string;
  node_id: string;
  node_kind: string;
  node_order: number;
  attempt: number;
  parent_frame_id: string | null;
  iteration_index: number | null;
  composition_child_index: number | null;
  isolation_key: string | null;
  status: string;
  start_event_seq: number | null;
  end_event_seq: number | null;
  input_digest: string | null;
  output_digest: string | null;
  output_refs: unknown[];
  node_task_id: string | null;
  node_run_id: string | null;
  producer_actor: string | null;
  reviewer_actor: string | null;
  executor_evidence: JsonObject;
  checkpoint: {
    id: string;
    rewind_point_id: string | null;
    snapshot_artifact_id: string | null;
    definition_hash: string;
    input_digest: string | null;
    output_digest: string | null;
    created_by: string;
    created_at: string;
    rewind_status: string | null;
    rewind_content_digest: string | null;
    rewind_workspace_generation: number | null;
    snapshot_hash: string | null;
  } | null;
  approval: JsonObject | null;
  wait: JsonObject | null;
  evidence_refs: RunStoryEvidenceRef[];
};

export type RunStoryNode = {
  node_key: string;
  node_id: string;
  node_kind: string;
  node_order: number;
  parent_frame_id: string | null;
  iteration_index: number | null;
  composition_child_index: number | null;
  isolation_key: string | null;
  status: string;
  latest_frame_id: string;
  frame_ids: string[];
  evidence_refs: RunStoryEvidenceRef[];
};

export type RunStoryEvent = RunTimelineEventInput & {
  id: string;
  payload?: JsonObject | null;
  backend?: string | null;
  model?: string | null;
  fallback_reason?: string | null;
  workflow_definition_version_id?: string | null;
};

export type EffectiveRunLimits = {
  available: boolean;
  work_mode: string | null;
  worker_lane: string | null;
  max_context_chars: number | null;
  max_tool_calls: number | null;
  max_evidence_items: number | null;
  require_evidence_artifact: boolean | null;
  max_ralph_iterations: number | null;
  monthly_spend_cents: number | null;
  sources: string[];
};

export type EffectiveRunConsumption = {
  tool_calls: number;
  retries: number;
  subagent_spawns: number;
  prompt_tokens: number | null;
  cached_input_tokens?: number | null;
  cache_creation_input_tokens?: number | null;
  completion_tokens: number | null;
  total_tokens: number | null;
  cost_usd: number | null;
  sources: string[];
};

export type EffectiveRunContract = {
  schema: "hsm.company_os.effective_run_contract.v1";
  authority: "server_projection_of_durable_run_evidence";
  limits: EffectiveRunLimits;
  consumption: EffectiveRunConsumption;
  terminal: {
    code: string;
    label: string;
    status: string;
    terminal: boolean;
    detail_code: string | null;
    source: string;
    evidence_refs: RunStoryEvidenceRef[];
  };
};

export type RunTrustAxis = {
  state: "pass" | "fail" | "unknown" | "needs_review" | "not_evaluated";
  label: string;
  reason_codes: string[];
  evidence_refs: RunStoryEvidenceRef[];
};

export type RunQualityEvidenceBinding = {
  evaluated_at: string | null;
  expires_at: string | null;
  eval_run_id: string | null;
  scorer_version: string | null;
  dataset_content_hash: string | null;
  instrument_verified: boolean | null;
  freshness_verified: boolean | null;
};

export type RunTrustVerdict = {
  schema: "hsm.company_os.trust_verdict.v1";
  execution_integrity: RunTrustAxis & { state: "pass" | "fail" | "unknown" };
  outcome_quality: RunTrustAxis & { state: "pass" | "fail" | "needs_review" | "not_evaluated" };
  recommendation: string;
  quality_evidence?: RunQualityEvidenceBinding;
};

export type RunStory = {
  schema: "hsm.company_os.run_story.v1";
  scope: { company_id: string; run_id: string; snapshot: "single_statement" };
  projection: {
    mode: "workflow" | "legacy";
    degraded: boolean;
    reasons: string[];
    result_withheld: boolean;
    completeness: Record<string, RunStoryWindow>;
    windows: Record<string, RunStoryWindow>;
  };
  run: {
    id: string;
    task_id: string | null;
    company_agent_id: string | null;
    external_system: string;
    status: string;
    terminal: boolean;
    outcome: string;
    settlement_pending: boolean;
    result_withheld: boolean;
    started_at: string;
    finished_at: string | null;
    summary: string | null;
    task: JsonObject;
    agent: JsonObject;
    current_blocker: {
      code: string;
      label: string;
      evidence_refs: RunStoryEvidenceRef[];
    } | null;
    next_action: RunStoryLegalAction;
    evidence_refs: RunStoryEvidenceRef[];
  };
  trust: RunTrustVerdict;
  definition: JsonObject | null;
  node_tree: RunStoryNode[];
  frames: RunStoryFrame[];
  events: RunStoryEvent[];
  decisions: RunStoryDecisionCard[];
  effective_run_contract: EffectiveRunContract;
  economics: {
    usage: JsonObject;
    spend_events: Array<JsonObject>;
  };
  receipts: {
    governed_execution_admission: JsonObject | null;
    terminal_run_receipts: Array<JsonObject>;
    quality_verdict: JsonObject | null;
    snapshots: Array<JsonObject>;
    rewind_points: Array<JsonObject>;
    forks: Array<JsonObject>;
    subagents: Array<JsonObject>;
    artifacts: Array<JsonObject>;
    bead_correlations: Array<JsonObject>;
    /** Governed tool effects bound to this run, each with its governance receipts. */
    effects: Array<JsonObject>;
  };
  conclusions: Array<{
    code: string;
    label: string;
    state: string;
    evidence_refs: RunStoryEvidenceRef[];
  }>;
  claim_checks: RunStoryClaimCheck[];
  legal_actions: RunStoryLegalAction[];
};

export type FrameOperationKind = "rewind" | "fork" | "replay";

export type FrameOperationPreview = {
  schema: "hsm.company_os.workflow_frame_operation_preview.v1";
  operation: FrameOperationKind;
  source: {
    run_id: string;
    frame_id: string;
    node_id: string;
    node_kind: string;
    frame_status: string;
    run_status: string;
    end_event_seq: number | null;
  };
  allowed: boolean;
  refusals: string[];
  state_effects: {
    restored: Array<JsonObject>;
    retained: string[];
    invalidated_in_successor: string[];
    history_mutated: false;
  };
  checkpoint: {
    id: string | null;
    rewind_point_id: string | null;
    snapshot_artifact_id: string | null;
    snapshot_hash: string | null;
  };
  replay_plan: {
    actions: Array<{
      source_frame_id: string;
      node_id: string;
      action_kind: string;
      label: string;
      classification: "reusable" | "re_executable" | "reconciliation_required" | "human_gated";
      effect: string;
      reason: string;
    }>;
    counts: Record<string, number>;
  };
  confirmation: {
    supported: boolean;
    reason: string;
    required_receipts: string[];
  };
};

export type SuccessorForkBranchInput = {
  label: string;
  workspace_slug: string;
  budget_scope: string;
};

export type SuccessorForkPreparation = {
  schema: "hsm.company_os.workflow_frame_successor_preparation.v1";
  source: {
    frame_id: string;
    workflow_run_id: string;
    checkpoint_id: string;
    end_event_seq: number;
    preparation_key: string;
  };
  fork: {
    id: string;
    branch_ids: string[];
    execution_intents: Array<JsonObject>;
  };
  next_actions: Record<string, string>;
  governance: JsonObject;
};

export type RunForkSpendEvidence = {
  branchId: string;
  runId: string | null;
  known: boolean;
  resultWithheld: boolean;
  eventCount: number;
  totalAmount: number | null;
  byUnit: Array<JsonObject>;
};

export type RunForkGateSelection = {
  schema: "hsm.company_os.run_fork_gate_selection.v1";
  fork_id: string;
  winner_branch_id: string;
  archived_branch_ids: string[];
  selected_by: string;
  spend_evidence: RunForkSpendEvidence[];
  authority: "authenticated_gate_only";
  settlement: "winner_and_losers_committed_by_company_os";
};

type RunStoryBoundaryValue = JsonValue | undefined;

function parseOperatorDisposition(value: RunStoryBoundaryValue): OperatorDisposition | null {
  switch (value) {
    case "read_only":
    case "governed":
    case "preview_only":
    case "unsupported":
      return value;
    default:
      return null;
  }
}

function isRecord(value: RunStoryBoundaryValue): value is JsonObject {
  return isRecordValue(value);
}

function parseOperatorVocabulary(value: RunStoryBoundaryValue): OperatorVocabulary {
  if (!isRecord(value) || value.schema !== OPERATOR_VOCABULARY_SCHEMA || value.version !== 1) {
    throw new Error("Operator vocabulary response uses an unsupported schema");
  }
  if (!Array.isArray(value.verbs)) throw new Error("Operator vocabulary response is missing verbs");
  const verbs = value.verbs.map((entry, index) => {
    if (!isRecord(entry)) throw new Error(`Operator vocabulary entry ${index + 1} is malformed`);
    const verb = isStringValue(entry.verb) ? entry.verb.trim() : "";
    const disposition = parseOperatorDisposition(entry.disposition);
    const authority = isStringValue(entry.authority) ? entry.authority.trim() : "";
    const evidence = isStringValue(entry.evidence) ? entry.evidence.trim() : "";
    const reason = isStringValue(entry.reason) ? entry.reason.trim() : "";
    if (
      !verb ||
      !disposition ||
      !authority ||
      !evidence ||
      !reason
    ) {
      throw new Error(`Operator vocabulary entry ${index + 1} is malformed`);
    }
    return {
      verb,
      disposition,
      authority,
      evidence,
      reason,
    };
  });
  return { schema: OPERATOR_VOCABULARY_SCHEMA, version: 1, verbs };
}

/**
 * Read the server-authored operator contract. This is metadata only: the
 * Console renders the returned dispositions and continues to take all action
 * affordances from the run-story legal_actions projection.
 */
export async function fetchOperatorVocabulary(
  apiBase: string,
  fetchImpl: FetchLike = fetch,
): Promise<OperatorVocabulary> {
  const response = await fetchImpl(companyOsUrl(apiBase, "/api/company/operator-vocabulary"));
  const body = await response.json().catch(() => ({}));
  if (!response.ok) {
    const error = isRecord(body) && isStringValue(body.error) ? body.error : response.statusText;
    throw new Error(error);
  }
  return parseOperatorVocabulary(body);
}

export async function fetchRunStory(
  apiBase: string,
  companyId: string,
  runId: string,
): Promise<RunStory> {
  const response = await fetch(
    companyOsUrl(
      apiBase,
      `/api/company/companies/${encodeURIComponent(companyId)}/agent-runs/${encodeURIComponent(runId)}/story`,
    ),
  );
  const rawBody = await response.json().catch(() => ({}));
  const body = isJsonValue(rawBody) ? rawBody : {};
  const bodyObject = isRecord(body) ? body : {};
  if (!response.ok) throw new Error(isStringValue(bodyObject.error) ? bodyObject.error : response.statusText);
  if (bodyObject.schema !== "hsm.company_os.run_story.v1") {
    throw new Error("Run story response uses an unsupported schema");
  }
  // SAFETY: the server-owned endpoint returned the expected schema discriminator above.
  return bodyObject as RunStory;
}

export async function fetchFrameOperationPreview(
  apiBase: string,
  companyId: string,
  runId: string,
  frameId: string,
  operation: FrameOperationKind,
): Promise<FrameOperationPreview> {
  const response = await fetch(
    companyOsUrl(
      apiBase,
      `/api/company/companies/${encodeURIComponent(companyId)}/agent-runs/${encodeURIComponent(runId)}/workflow-frames/${encodeURIComponent(frameId)}/operations/preview?operation=${operation}`,
    ),
  );
  const rawBody = await response.json().catch(() => ({}));
  const body = isJsonValue(rawBody) && isRecord(rawBody) ? rawBody : {};
  if (!response.ok) throw new Error(isStringValue(body.error) ? body.error : response.statusText);
  if (body.schema !== "hsm.company_os.workflow_frame_operation_preview.v1") {
    throw new Error("Frame operation preview uses an unsupported schema");
  }
  // SAFETY: the server-owned endpoint returned the expected schema discriminator above.
  return body as FrameOperationPreview;
}

export async function prepareSuccessorFork(
  apiBase: string,
  companyId: string,
  runId: string,
  frameId: string,
  sourceCheckpointId: string,
  branches: SuccessorForkBranchInput[],
): Promise<SuccessorForkPreparation> {
  const response = await fetch(
    companyOsUrl(
      apiBase,
      `/api/company/companies/${encodeURIComponent(companyId)}/agent-runs/${encodeURIComponent(runId)}/workflow-frames/${encodeURIComponent(frameId)}/successor/prepare`,
    ),
    {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ source_checkpoint_id: sourceCheckpointId, branches }),
    },
  );
  const rawBody = await response.json().catch(() => ({}));
  const body = isJsonValue(rawBody) && isRecord(rawBody) ? rawBody : {};
  if (!response.ok) {
    const message = isStringValue(body.message) ? body.message : isStringValue(body.error) ? body.error : response.statusText;
    throw new Error(message);
  }
  if (body.schema !== "hsm.company_os.workflow_frame_successor_preparation.v1") {
    throw new Error("Successor fork preparation uses an unsupported schema");
  }
  // SAFETY: the server-owned endpoint returned the expected schema discriminator above.
  return body as SuccessorForkPreparation;
}

/**
 * Select one prepared fork branch through the authenticated Company OS Gate.
 *
 * The body intentionally carries only the branch identity and rationale. The
 * server recomputes settlement, workspace evidence, and spend, so a Console
 * caller cannot turn a copied score or client-supplied cost into authority.
 * `principalToken` is optional for direct Company OS callers; the Next proxy
 * normally forwards the HttpOnly principal session automatically.
 */
export async function selectRunForkWinner(
  apiBase: string,
  companyId: string,
  forkId: string,
  winnerBranchId: string,
  rationale: string,
  principalToken?: string,
  fetchImpl: FetchLike = fetch,
): Promise<RunForkGateSelection> {
  const headers: RunStoryRequestHeaders = {
    "content-type": "application/json",
  };
  const token = principalToken?.trim();
  if (token) headers["x-hsm-principal-token"] = token;
  const response = await fetchImpl(
    companyOsUrl(
      apiBase,
      `/api/company/companies/${encodeURIComponent(companyId)}/run-forks/${encodeURIComponent(forkId)}/select`,
    ),
    {
      method: "POST",
      headers,
      body: JSON.stringify({
        winner_branch_id: winnerBranchId,
        rationale: rationale.trim(),
      }),
    },
  );
  const rawBody = await response.json().catch(() => ({}));
  const body = isJsonValue(rawBody) && isRecord(rawBody) ? rawBody : {};
  if (!response.ok) {
    const code = isStringValue(body.code) ? body.code : null;
    const error = isStringValue(body.error) ? body.error : response.statusText;
    const detail = code ? `${error} (${code})` : error;
    throw new Error(detail ?? response.statusText);
  }
  if (body.schema !== "hsm.company_os.run_fork_gate_selection.v1") {
    throw new Error("Gate selection response uses an unsupported schema");
  }
  if (!isStringValue(body.fork_id) || body.fork_id.length === 0 || body.winner_branch_id !== winnerBranchId || !Array.isArray(body.archived_branch_ids)) {
    throw new Error("Gate selection response is missing durable winner evidence");
  }
  // SAFETY: the server-owned endpoint passed schema, winner identity, and archive-list checks above.
  return body as RunForkGateSelection;
}
