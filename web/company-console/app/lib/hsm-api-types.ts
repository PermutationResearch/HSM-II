import type { JsonObject, JsonValue } from "@/app/lib/json-value";

/** Raw JSON shapes from `hsm_console` Company OS (keep in sync with Rust handlers). */

export type HsmCompanyHealth = {
  postgres_configured?: boolean;
  postgres_ok?: boolean;
  http_status?: number;
  error?: string;
  detail?: string;
  upstream?: string;
  agent_runtime?: {
    worker?: {
      primary_provider?: string;
      default_llm_model?: string;
      execute_worker?: boolean;
      llm_providers?: string[];
    };
  };
  model_gateway?: {
    openrouter_platform_key_configured?: boolean;
    active_gateway_scope?: string | null;
  };
};

export type HsmSetupReadinessStatus =
  | "ready"
  | "failed"
  | "stale"
  | "not_observed"
  | "not_configured";

export type HsmSetupReadinessCheck = {
  id: "api" | "model" | "worker" | "mcp" | "desktop";
  required: boolean;
  status: HsmSetupReadinessStatus;
  observed_at: string | null;
  fresh_until: string | null;
  evidence: JsonObject;
};

export type HsmSetupReadiness = {
  schema: "company_os.setup_readiness.v1";
  company_id: string;
  observed_at: string;
  overall: {
    status: "ready" | "blocked";
    ready: boolean;
  };
  checks: HsmSetupReadinessCheck[];
  next_actions: string[];
};

/** Raw `/api/health` envelope used by the compatibility dashboard adapter. */
export type HsmHealthResponse = {
  status: string;
  service: string;
};

/** Raw `/api/console/stats` envelope used by the compatibility dashboard adapter. */
export type HsmCompanyStats = {
  home: string;
  trail_lines: number;
  memory_markdown_files: number;
  agents_enabled: number;
  tasks_in_progress: number;
  company_os: boolean;
};

export type HsmCompanyRow = {
  id: string;
  slug: string;
  display_name: string;
  hsmii_home?: string | null;
  issue_key_prefix?: string;
  /** Company-wide Markdown for LLM context (PATCH company). */
  context_markdown?: string | null;
  created_at: string;
};

export type HsmTaskRun = {
  run_id?: string;
  status: string;
  tool_calls: number;
  log_tail: string;
  finished_at?: string | null;
  updated_at?: string | null;
};

export type HsmTaskRow = {
  id: string;
  company_id?: string;
  title: string;
  state: string;
  specification?: string | null;
  owner_persona?: string | null;
  checked_out_by?: string | null;
  checked_out_until?: string | null;
  priority?: number;
  display_number?: number | null;
  decision_mode?: string;
  /** Surfaces in human inbox (agent escalation) */
  requires_human?: boolean;
  due_at?: string | null;
  run?: HsmTaskRun | null;
  /** Paperclip-style work container */
  project_id?: string | null;
  /** Relative to company `hsmii_home`; JSON array from API */
  workspace_attachment_paths?: unknown;
  /** JSON array of `{ kind, ref }` (skill | sop | tool | pack | agent | mode | label | …) */
  capability_refs?: unknown;
};

/** Read-only decision-episode index used by the recurring-overrides review surface. */
export type HsmDecisionEpisodeListItem = {
  episode_id: string;
  decision_key: string;
  dri_ref: string;
  opened_at: string;
  outcome_horizon_at: string;
};

export type HsmDecisionOption = {
  key: string;
  label: string;
};

export type HsmDecisionRecommendationProvenance = {
  provider: string;
  requested_model: string;
  reported_model: string | null;
  checkpoint: string | null;
  provider_thread_id: string;
  inference_receipt_id: string;
  input_digest: string;
  output_digest: string;
};

export type HsmDecisionRecommendation = {
  option_key: string;
  rationale: string;
  model_provenance?: HsmDecisionRecommendationProvenance;
};

export type HsmDecisionMissingContext = {
  key: string;
  detail: string;
};

export type HsmDecisionIntervention = {
  kind: string;
  selected_option_key: string | null;
  actor_ref: string;
  rationale: string;
  reason_codes: string[];
  missing_context: HsmDecisionMissingContext[];
};

export type HsmDecisionResolution = {
  option_key: string;
  mode: string;
};

export type HsmDecisionOutcome = {
  status: string;
  summary: string;
};

/** The safe, displayable portion of a Decision Story response. */
export type HsmDecisionStory = {
  schema: string;
  decision_key: string;
  open: {
    episode_id: string;
    task_id?: string | null;
    question: string;
    alternatives: HsmDecisionOption[];
    opened_at: string;
  };
  recommendations: HsmDecisionRecommendation[];
  interventions: HsmDecisionIntervention[];
  resolution: HsmDecisionResolution | null;
  outcomes: HsmDecisionOutcome[];
};

export type HsmPapercutCategory =
  | "dead-end"
  | "broken-tool"
  | "flaky-command"
  | "friction"
  | "other";

export type HsmPapercutSeverity = "info" | "low" | "medium" | "high" | "critical";
export type HsmPapercutStatus = "open" | "promoted" | "resolved";

/** Company-scoped aggregate; immutable evidence is retained in occurrence rows server-side. */
export type HsmPapercutRow = {
  id: string;
  company_id: string;
  fingerprint: string;
  summary: string;
  latest_context?: string | null;
  category: HsmPapercutCategory;
  severity: HsmPapercutSeverity;
  status: HsmPapercutStatus;
  occurrence_count: number;
  latest_run_id?: string | null;
  latest_task_id?: string | null;
  latest_step_index?: number | null;
  latest_step_external_id?: string | null;
  latest_tool_call_id?: string | null;
  latest_tool_name?: string | null;
  opened_by: string;
  last_observed_by: string;
  promoted_task_id?: string | null;
  promoted_at?: string | null;
  promoted_by?: string | null;
  resolved_at?: string | null;
  resolved_by?: string | null;
  resolution_note?: string | null;
  first_seen_at: string;
  last_seen_at: string;
};

export type HsmPapercutStats = {
  open: number;
  recurring: number;
  high_priority_open: number;
  promoted: number;
  occurrences: number;
};

export type HsmPapercutList = {
  papercuts: HsmPapercutRow[];
  stats: HsmPapercutStats;
};

/** One immutable observation retained behind a deduplicated papercut aggregate. */
export type HsmPapercutOccurrence = {
  id: string;
  company_id: string;
  papercut_id: string;
  run_id?: string | null;
  task_id?: string | null;
  step_index?: number | null;
  step_external_id?: string | null;
  tool_call_id?: string | null;
  tool_name?: string | null;
  authenticated_actor: string;
  summary: string;
  context?: string | null;
  category: HsmPapercutCategory;
  severity: HsmPapercutSeverity;
  occurred_at: string;
};

export type HsmPapercutOccurrenceList = {
  occurrences: HsmPapercutOccurrence[];
  total: number;
};

export type HsmProjectRow = {
  id: string;
  company_id: string;
  title: string;
  description?: string | null;
  status: string;
  sort_order: number;
  created_at: string;
  updated_at: string;
};

/** Company catalog for task labels (`capability_refs` entries with `kind: "label"`). */
export type HsmIssueLabelRow = {
  id: string;
  company_id: string;
  slug: string;
  display_name: string;
  description?: string | null;
  sort_order: number;
  created_at: string;
  updated_at: string;
};

/** Postgres-backed shared/agent memory entries */
export type HsmCompanyMemoryEntry = {
  id: string;
  company_id: string;
  scope: string;
  company_agent_id?: string | null;
  title: string;
  body: string;
  tags: string[];
  source: string;
  summary_l0?: string | null;
  summary_l1?: string | null;
  created_at: string;
  updated_at: string;
};

export type HsmMemoryArtifact = {
  id: string;
  company_id: string;
  memory_id?: string | null;
  media_type: string;
  source_type: string;
  source_uri?: string | null;
  storage_uri?: string | null;
  title?: string | null;
  checksum?: string | null;
  size_bytes?: number | null;
  extraction_status:
    | "queued"
    | "extracting"
    | "chunked"
    | "summarized"
    | "indexed"
    | "retry_waiting"
    | "failed"
    | "dead_letter";
  extraction_provider?: string | null;
  retry_count: number;
  last_error?: string | null;
  document_date?: string | null;
  event_date?: string | null;
  valid_from?: string | null;
  valid_to?: string | null;
  entity_type?: string | null;
  entity_id?: string | null;
  contains_pii: boolean;
  redacted_text?: string | null;
  extracted_text?: string | null;
  metadata?: JsonObject;
  created_at: string;
  updated_at: string;
};

export type HsmMemoryChunk = {
  id: string;
  artifact_id: string;
  memory_id?: string | null;
  chunk_index: number;
  text: string;
  summary_l0?: string | null;
  summary_l1?: string | null;
  token_count: number;
  modality: string;
  page_number?: number | null;
  time_start_ms?: number | null;
  time_end_ms?: number | null;
  entity_type?: string | null;
  entity_id?: string | null;
  document_date?: string | null;
  event_date?: string | null;
  valid_from?: string | null;
  valid_to?: string | null;
  source_range?: JsonObject;
  contains_pii: boolean;
  redacted_text?: string | null;
};

export type HsmMemoryMatch = {
  id: string;
  matched_via: string[];
  supporting_chunks: Array<{
    chunk_id: string;
    chunk_index: number;
    text: string;
    modality: string;
    source_label?: string | null;
  }>;
  lineage_summary?: string | null;
  latest_version_only: boolean;
};

export type HsmMemoryInspect = {
  memory: HsmCompanyMemoryEntry & {
    supersedes_memory_id?: string | null;
    is_latest: boolean;
    version: number;
    document_date?: string | null;
    event_date?: string | null;
    valid_from?: string | null;
    valid_to?: string | null;
    entity_type?: string | null;
    entity_id?: string | null;
    source_type?: string | null;
    source_uri?: string | null;
    chunk_id?: string | null;
    source_range?: JsonObject | null;
    contains_pii: boolean;
    redacted_body?: string | null;
    primary_artifact_id?: string | null;
    source_artifact_count: number;
    chunk_count: number;
  };
  artifacts: HsmMemoryArtifact[];
  chunks: HsmMemoryChunk[];
  lineage: Array<{
    id: string;
    version: number;
    is_latest: boolean;
    supersedes_memory_id?: string | null;
  }>;
};

export type HsmCompanyAgentRow = {
  id: string;
  company_id: string;
  name: string;
  role: string;
  title?: string | null;
  capabilities?: string | null;
  reports_to?: string | null;
  adapter_type?: string | null;
  adapter_config?: unknown;
  briefing?: string | null;
  status: string;
  budget_monthly_cents?: number | null;
  sort_order?: number;
  created_at?: string;
  updated_at?: string;
};

export type HsmCompanyCredential = {
  id: string;
  company_id: string;
  provider_key: string;
  label: string;
  env_var?: string | null;
  masked_preview: string;
  notes?: string | null;
  status: "connected" | "missing" | "error";
  metadata?: JsonObject;
  created_at: string;
  updated_at: string;
};

export type HsmSkillBankEntry = {
  id?: string;
  company_id?: string;
  slug: string;
  name: string;
  description: string;
  body?: string;
  skill_path?: string;
  source?: string;
  updated_at?: string;
  linked_agents?: string[];
  linked_agent_count?: number;
  company_count?: number;
  company_names?: string[];
};

export type HsmBrowserProviderStatus = {
  key: string;
  label: string;
  kind: string;
  configured: boolean;
  credential_preview?: string | null;
  api_base: string;
  prompt_cache_enabled?: boolean;
  thinking_prefill_enabled?: boolean;
};

export type HsmThreadSession = {
  id: string;
  company_id: string;
  session_key: string;
  title: string;
  participants: string[];
  state: JsonObject;
  is_active: boolean;
  created_by?: string | null;
  created_at: string;
  updated_at: string;
};

export type HsmMissionControlSummary = {
  autonomy_policy?: {
    autonomy_enabled?: boolean | null;
    kill_switch?: boolean | null;
    quiet_hours_start_utc?: number | null;
    quiet_hours_end_utc?: number | null;
    max_concurrent_runs?: number | null;
    daily_budget_usd?: number | null;
    updated_by?: string | null;
  } | null;
  ops: {
    pending_approvals: number;
    running_connector_ops: number;
    active_schedules: number;
    automation_queue: number;
    recent_incidents_48h: number;
  };
  kpis: Array<{
    kpi_key: string;
    value: number;
    snapshot_at: string;
    target_value?: number | null;
    direction?: string | null;
    target_enabled?: boolean;
  }>;
};

export type HsmAdmissionState =
  | "ready"
  | "needs_setup"
  | "running"
  | "needs_human"
  | "held"
  | "blocked"
  | "reconcile";

export type HsmAdmissionPolicy = {
  configured: boolean;
  autonomyEnabled: boolean;
  killSwitch: boolean;
  maxConcurrentRuns: number | null;
  dailyBudgetCents: number | null;
  activeCompanyRuns: number;
  dailySpendCents: number;
  agentRef: string;
  agentExists: boolean;
  agentMonthlyBudgetCents: number | null;
  agentMonthlySpendCents: number;
  updatedBy: string | null;
  updatedAt: string | null;
};

export type HsmAdmissionDecision = {
  taskId: string;
  beadId: string | null;
  title: string;
  priority: number;
  taskState: string;
  agentRef: string | null;
  state: HsmAdmissionState;
  primaryReasonCode: string;
  nextAction: { kind: string; label: string };
  recommendation: {
    score: number;
    capabilityFit: string;
    requiredSkills: string[];
    matchedSkills: string[];
    evidenceStatus: string;
    evaluatedAt: string;
  } | null;
  identity: {
    taskId: string;
    beadId: string | null;
    selectionDecisionId: string | null;
    runId: string | null;
    receiptId: string | null;
  };
  /** Present only while an operator override is in force for this candidate. */
  override: HsmAdmissionOverrideEntry | null;
  execution: {
    runStatus: string | null;
    outboxStatus: string | null;
  };
};

export type HsmAdmissionControl = {
  schema: "company_os.admission_control.v1";
  companyId: string;
  generatedAt: string;
  agentRef: string;
  authority: string;
  policy: HsmAdmissionPolicy;
  summary: {
    total: number;
    executableNow: number;
    counts: Record<HsmAdmissionState, number>;
  };
  decisions: HsmAdmissionDecision[];
};

export type HsmAdmissionPolicyInput = {
  agent_ref: string;
  autonomy_enabled: boolean;
  kill_switch: boolean;
  max_concurrent_runs: number;
  daily_budget_cents: number;
  agent_monthly_budget_cents: number;
};

export type HsmAdmissionPolicyPreview = {
  schema: "company_os.admission_policy_preview.v1";
  advisoryOnly: true;
  recommendationsEvaluated: number;
  receiptAndGateReady: number;
  before: { executableNow: number; blockingReason: string | null };
  after: {
    executableNow: number;
    availableRunSlots: number;
    blockingReason: string | null;
    taskIds: string[];
  };
  stillBlocked: number;
  note: string;
};

/** `GET /api/company/companies/:id/admission-control/lease-conflicts` */
export type HsmAdmissionLeaseConflicts = {
  schema: "company_os.admission_lease_conflicts.v1";
  active_exclusive: { path: string; agent_id: string; mode: string; expires_at: string }[];
  recent_conflicts: { path: string; agent_id: string; detail: JsonObject; at: string }[];
  truncated: boolean;
};

/** `GET /api/company/companies/:id/admission-control/coordination-evidence` */
export type HsmAdmissionCoordinationChannel = {
  channel_id: string;
  kind: string;
  name: string | null;
  bead_id: string | null;
  messages: number;
  distinct_senders: number;
  head_sequence: number;
  last_message_at: string;
  acked_messages: number;
  unacked_overdue: number;
  delivery_cursors: number;
  max_delivery_lag: number | null;
};

export type HsmAdmissionCoordination = {
  schema: "company_os.admission_coordination.v1";
  window_hours: number;
  ack_deadline_minutes: number;
  truncated: boolean;
  channels: HsmAdmissionCoordinationChannel[];
};

/** `GET /api/company/companies/:id/admission-control/selection-decisions` */
export type HsmAdmissionSelectionDecision = {
  decision_id: string;
  task_id: string;
  agent_ref: string | null;
  selector_version: string;
  score: number;
  score_components: JsonObject;
  required_skills: unknown;
  matched_skills: unknown;
  capability_fit: string;
  recommendation: JsonObject;
  receipt_id: string;
  at: string;
};

export type HsmAdmissionSelection = {
  schema: "company_os.admission_selection.v1";
  window_hours: number;
  truncated: boolean;
  decisions: HsmAdmissionSelectionDecision[];
};

/** `GET /api/company/companies/:id/admission-control/claims` */
export type HsmAdmissionClaim = {
  decision_id: string;
  operation_id: string;
  task_id: string;
  score: number;
  capability_fit: string;
  operation: string;
  operation_status: string;
  claimed_at: string;
};

export type HsmAdmissionClaims = {
  schema: "company_os.admission_claims.v1";
  window_hours: number;
  truncated: boolean;
  claims: HsmAdmissionClaim[];
};

/** `GET /api/company/companies/:id/admission-control/memory-evidence` */
export type HsmAdmissionMemoryEvidenceItem = {
  evidence_id: string;
  bead_id: string;
  task_id: string;
  snapshot_digest: string;
  source_revision: string;
  gate_summary: JsonObject;
  capacity_summary: JsonObject;
  receipt_id: string;
  captured_at: string;
  expires_at: string;
  stale: boolean;
};

export type HsmAdmissionMemoryEvidence = {
  schema: "company_os.admission_memory_evidence.v1";
  window_hours: number;
  truncated: boolean;
  evidence: HsmAdmissionMemoryEvidenceItem[];
};

/**
 * `GET /api/company/companies/:id/admission-control/overrides`
 *
 * One authenticated operator action. `hold` withholds a candidate from
 * admission, `release` deliberately clears a hold, and `rollback` reverts one
 * prior override as a correction (naming it in `supersedes_id`). The ledger is
 * append-only; effective state is derived from it.
 */
export type HsmAdmissionOverrideEntry = {
  id: string;
  task_id: string;
  action: "hold" | "release" | "rollback";
  /** Only on ledger rows, and only for rollbacks. */
  supersedes_id?: string | null;
  reason: string;
  actor: string;
  receipt_id: string;
  created_at: string;
};

export type HsmAdmissionOverrides = {
  schema: "company_os.admission_overrides.v1";
  window_hours: number;
  truncated: boolean;
  /** At most one entry per task: the override in force right now. */
  effective: HsmAdmissionOverrideEntry[];
  ledger: HsmAdmissionOverrideEntry[];
  authority: string;
};

/** Receipt returned by both override mutations. */
export type HsmAdmissionOverrideReceipt = {
  schema: "company_os.admission_override_receipt.v1";
  receiptId: string;
  taskId: string;
  action: "hold" | "release" | "rollback";
  held: boolean;
  overrideId?: string;
  rollbackId?: string;
  revertedOverrideId?: string;
};

export type HsmAdmissionOverrideInput = {
  task_id: string;
  directive: "hold" | "release";
  reason: string;
};

export type HsmAdmissionOverrideRollbackInput = {
  override_id: string;
  reason: string;
};

/** `GET /api/company/companies/:id/spend/summary` */
export type HsmSpendSummaryRow = {
  company_id: string;
  total_usd: number;
  last_7d_usd?: number;
  projected_monthly_usd?: number;
  cost_per_task_usd?: number;
  distinct_tasks_with_spend?: number;
  by_kind: { kind: string; amount_usd: number }[];
};

/** `GET /api/company/companies/:id/goals` row */
export type HsmGoalRow = {
  id: string;
  company_id: string;
  parent_goal_id: string | null;
  title: string;
  description: string | null;
  status: string;
  created_at: string;
};

/** `intelligence_signals` table row */
export type HsmSignalRow = {
  id: string;
  kind: string;
  description: string;
  severity: number;
  composition_success: boolean | null;
  escalated_to: string | null;
  created_at: string;
};

/** `governance_events` rows returned in intelligence summary workflow_feed */
export type HsmWorkflowFeedEvent = {
  id: string;
  actor: string;
  action: string;
  subject_type: string;
  subject_id: string;
  payload: JsonObject;
  created_at: string;
};

/** `GET /api/company/companies/:id/intelligence/summary` */
export type HsmIntelligenceSummary = {
  company_id: string;
  source: string;
  goals: { total: number; active: number };
  tasks: {
    total: number;
    open: number;
    in_progress: number;
    done_or_closed: number;
    requires_human_open: number;
    checked_out_now: number;
  };
  workforce: { agents_non_terminated: number };
  spend: { total_usd: number };
  workflow_feed: HsmWorkflowFeedEvent[];
  signals?: {
    recent: HsmSignalRow[];
    by_kind_7d: Record<string, number>;
  };
  error?: string;
};

/** `GET /api/company/companies/:id/self-improvement/summary` */
export type HsmSelfImprovementSummary = {
  total_failures_7d: number;
  repeat_failure_rate_7d: number;
  first_pass_success_rate_7d: number;
  proposals_created_7d: number;
  proposals_applied_7d: number;
  rollback_rate_7d: number;
  avg_recovery_hours_7d?: number | null;
};

export type HsmSelfImprovementProposal = {
  id: string;
  failure_event_id?: string | null;
  proposal_type: string;
  target_surface: string;
  patch_kind: string;
  rationale: string;
  status: "proposed" | "replay_passed" | "replay_failed" | "applied" | "rejected" | "rolled_back";
  auto_apply_eligible: boolean;
  replay_passed?: boolean | null;
  replay_report?: JsonObject | null;
  applied_at?: string | null;
  created_at: string;
};

/** `GET .../promotions` — store promotion audit row */
export type HsmStorePromotion = {
  id: string;
  company_id: string;
  source_store: "roodb" | "ladybug" | "sqlite";
  source_id: string;
  source_snapshot: JsonObject;
  target_table: string;
  target_id?: string | null;
  promoted_by: string;
  status: "promoted" | "rolled_back" | "superseded";
  created_at: string;
};

/** `GET .../agents/:agentId/inventory` — company skill row without body */
export type HsmCompanySkillSummary = {
  id: string;
  slug: string;
  name: string;
  description: string;
  skill_path: string;
  source: string;
  updated_at: string;
  on_agent_roster?: boolean;
};

export type HsmAgentInventoryInstructionFile = {
  path: string;
  name: string;
  size_bytes: number;
  modified_at?: string | null;
};

/** `GET /api/company/companies/:id/agents/:agentId/inventory` */
export type HsmAgentInventory = {
  agent: {
    id: string;
    company_id: string;
    name: string;
    role: string;
    title?: string | null;
    capabilities?: string | null;
    adapter_type?: string | null;
    adapter_config?: unknown;
    briefing_preview?: string | null;
  };
  roster_skill_refs: string[];
  skills_linked: { ref: string; skill: HsmCompanySkillSummary }[];
  unresolved_skill_refs: string[];
  company_skills_catalog: HsmCompanySkillSummary[];
  instruction_markdown_files: HsmAgentInventoryInstructionFile[];
  hsmii_home_configured: boolean;
};

// Declared as type aliases, not interfaces: TypeScript grants object type aliases
// an implicit index signature, so this payload satisfies the NdjsonLine
// `JsonObject` constraint when written to the chat stream. An interface would
// need either a cast at the write site or an index signature that lets any key
// in — both worse than this.
export type ContextSectionUsage = {
  /** stable key: identity|date|vision|policy|context_map|skill|team|skills|memory|security|bundle */
  section: string;
  /** display label, e.g. "Company vision" */
  label: string;
  chars: number;
  /** ceil(chars / 4) — SAME divisor as crates/hsm-agent-context/src/estimate.rs:27-33 */
  tokens: number;
};

export type ContextWindowUsage = {
  schema: "company_os.context_window_usage.v1";
  /** denominator; LcmConfig.context_limit (src/lcm/mod.rs:115) */
  window_tokens: number;
  /** sum of sections[].tokens */
  estimated_prompt_tokens: number;
  /** exact provider count when known, else null */
  provider_prompt_tokens: number | null;
  /** fraction where compaction actually fires (src/lcm/mod.rs:112 hard_threshold_percent) */
  compaction_threshold_percent: number;
  sections: ContextSectionUsage[];
};

/** LcmConfig.context_limit — echoed from src/lcm/mod.rs:115. */
export const CONTEXT_WINDOW_TOKENS = 262_144;

/** LcmConfig.hard_threshold_percent — echoed from src/lcm/mod.rs:112. */
export const CONTEXT_COMPACTION_THRESHOLD_PERCENT = 0.85;

/**
 * One accounting row for a prompt section. `tokens` is an ESTIMATE
 * (chars/4, the divisor the Rust context estimator uses), never an exact count.
 */
export function contextSectionUsage(
  section: string,
  label: string,
  text: string,
): ContextSectionUsage {
  return { section, label, chars: text.length, tokens: Math.ceil(text.length / 4) };
}

/** Collapse duplicate section keys by summing chars/tokens, preserving first-seen order. */
export function mergeContextSections(raw: ContextSectionUsage[]): ContextSectionUsage[] {
  const byKey = new Map<string, ContextSectionUsage>();
  for (const row of raw) {
    const seen = byKey.get(row.section);
    if (seen) {
      seen.chars += row.chars;
      seen.tokens += row.tokens;
      continue;
    }
    byKey.set(row.section, { ...row });
  }
  return [...byKey.values()];
}

/**
 * Assemble the gauge payload. `providerPromptTokens` is the exact provider count when
 * the provider reported one, else null — the UI marks the figure estimated in that case.
 * `sections` is always an estimate regardless.
 */
export function buildContextWindowUsage(
  raw: ContextSectionUsage[],
  providerPromptTokens: number | null,
): ContextWindowUsage {
  const sections = mergeContextSections(raw);
  return {
    schema: "company_os.context_window_usage.v1",
    window_tokens: CONTEXT_WINDOW_TOKENS,
    estimated_prompt_tokens: sections.reduce((sum, row) => sum + row.tokens, 0),
    provider_prompt_tokens: providerPromptTokens,
    compaction_threshold_percent: CONTEXT_COMPACTION_THRESHOLD_PERCENT,
    sections,
  };
}

/** `GET /api/company/companies/:id/ops/overview` */
export type HsmCompanyOpsOverview = {
  company: HsmCompanyRow;
  profile?: HsmCompanyProfile | null;
  ops_config: {
    loaded: boolean;
    path?: string | null;
    error?: string | null;
    summary?: unknown;
  };
  overview: {
    goals_total: number;
    tasks_total: number;
    tasks_open: number;
    tasks_requires_human: number;
    agents_total: number;
    spend_total_usd: number;
    month: string;
  };
  budgets: Array<{
    id: string;
    scope: "company" | "role" | string;
    role_id?: string | null;
    kind: string;
    cap_monthly: number;
    hard_stop: boolean;
    usage_usd?: number | null;
    utilization?: number | null;
    over_cap?: boolean | null;
    enforcement_ready?: boolean;
  }>;
  heartbeats?: {
    configured?: unknown;
    runtime_state?: unknown;
  };
  tickets?: unknown;
  ticket_sync?: {
    configured_tickets?: number;
    created?: number;
    updated?: number;
    skipped?: boolean;
    reason?: string;
    error?: string;
  };
  org?: unknown;
  governance_recent: HsmWorkflowFeedEvent[];
  spend: {
    total_usd: number;
    by_kind: Array<{ kind: string; amount_usd: number }>;
    by_agent_ref: Array<{ agent_ref: string; amount_usd: number }>;
  };
  /** Counted from Company OS run records over the last `window_days`. */
  audit: {
    source?: "company_os";
    window_days?: number;
    runs?: number;
    tool_calls?: number;
    failed_tool_calls?: number;
    error?: string;
  };
  roi?: {
    avg_cycle_time_hours_30d: number;
    manual_interventions_per_task_7d: number;
    retries_per_task_7d: number;
    tasks_closed_per_day_14d: number;
    tasks_created_7d: number;
    manual_interventions_7d: number;
    retries_7d: number;
  };
  universality?: {
    profile_size_tier: string;
    profile_business_model: string;
    time_to_first_value_hours?: number | null;
    setup_completion_rate: number;
    template_adoption_events_30d: number;
    cost_per_resolved_operation: number | null;
  };
  integration_status: JsonObject;
};

export type HsmCompanyConnector = {
  id: string;
  company_id: string;
  connector_key: string;
  label: string;
  provider_key: string;
  base_url?: string | null;
  auth_mode: string;
  credential_provider_key?: string | null;
  policy: JsonObject;
  status: string;
  last_success_at?: string | null;
  last_failure_at?: string | null;
  last_error?: string | null;
  metadata: JsonObject;
  created_at: string;
  updated_at: string;
};

export type HsmConnectorTemplate = {
  support_class?: "core" | "supported_optional" | "preview" | "unavailable";
  support_reason?: string;
  key: string;
  label: string;
  category: string;
  provider_key: string;
  auth_mode: string;
  native_runtime?: string;
  executor_namespace?: string;
  discovery_url?: string;
  recommendation?: "must_have" | "optional" | "deferred" | string;
};

export type HsmConnectorAccount = {
  id: string;
  company_id: string;
  provider: string;
  account_ref: string;
  status: string;
  account_label?: string | null;
  connector_key?: string | null;
  user_ref?: string | null;
  credential_provider_key?: string | null;
  scopes: string[];
  config_meta: JsonObject;
  has_auth_state?: boolean;
  auth_state?: JsonObject;
  token_refresh_status?: string | null;
  token_expires_at?: string | null;
  access_token_hint?: string | null;
  last_success_at?: string | null;
  last_failure_at?: string | null;
  last_error?: string | null;
  ownership_scope?: "member_owned" | "company_shared";
  can_manage_agent_grants?: boolean;
  created_at: string;
  updated_at: string;
};

export type HsmConnectorAccountAgentGrant = {
  id: string;
  agent_id: string;
  agent_name: string;
  agent_role: string;
  status: "active" | "revoked" | string;
  revision: number;
  granted_at: string;
  revoked_at?: string | null;
  updated_at: string;
};

export type HsmConnectorAccountAgentGrantResponse = {
  account_id: string;
  owner_membership_id: string;
  agents: Array<{ id: string; name: string; role: string }>;
  grants: HsmConnectorAccountAgentGrant[];
};

export type HsmConnectorCatalogResponse = {
  templates: Array<
    HsmConnectorTemplate & {
      configured_connectors?: number;
      linked_accounts?: number;
      catalog_tools?: number;
      trigger_kinds?: string[];
      notes?: string;
    }
  >;
  summary: {
    active_sessions: number;
    active_triggers: number;
    mcp_gateway_url?: string | null;
  };
};

export type HsmConnectorSession = {
  id: string;
  company_id: string;
  session_key: string;
  user_ref?: string | null;
  thread_id?: string | null;
  linked_accounts: unknown[];
  preferred_connectors: unknown[];
  allowed_toolkits: unknown[];
  context_meta: JsonObject;
  status: string;
  last_active_at: string;
  created_at: string;
  updated_at: string;
};

export type HsmConnectorSessionTemplate = {
  company_id: string;
  role_key: string;
  label?: string | null;
  linked_accounts: unknown[];
  preferred_connectors: unknown[];
  allowed_toolkits: unknown[];
  context_meta: JsonObject;
  created_at: string;
  updated_at: string;
};

export type HsmTriggerSubscription = {
  id: string;
  company_id: string;
  connector_key: string;
  provider_key: string;
  account_ref?: string | null;
  event_type: string;
  trigger_kind: string;
  filter_spec: JsonObject;
  action_type: string;
  action_payload: JsonObject;
  target_session_key?: string | null;
  status: string;
  last_delivered_at?: string | null;
  last_error?: string | null;
  created_by?: string | null;
  created_at: string;
  updated_at: string;
};

export type HsmTriggerDelivery = {
  id: string;
  company_id: string;
  subscription_id: string;
  outcome: string;
  detail: JsonObject;
  created_at: string;
};

export type HsmExecutorStatus = {
  running: boolean;
  url: string;
  tool_count?: number;
  connected_sources?: string[];
  error?: string;
};

export type HsmEmailOperatorQueueItem = {
  id: string;
  company_id: string;
  connector_key?: string | null;
  mailbox: string;
  thread_id?: string | null;
  message_id?: string | null;
  from_address: string;
  subject: string;
  body_text: string;
  suggested_reply?: string | null;
  suggested_by_agent?: string | null;
  status: string;
  owner_decision?: string | null;
  decided_by?: string | null;
  decided_at?: string | null;
  sent_at?: string | null;
  metadata: JsonObject;
  created_at: string;
  updated_at: string;
};

export type HsmCompanyProfile = {
  company_id: string;
  industry: string;
  business_model: string;
  channel_mix: unknown;
  compliance_level: string;
  size_tier: "solo" | "team" | "org" | string;
  inferred: boolean;
  profile_source: string;
  metadata: JsonObject;
  created_at: string;
  updated_at: string;
};

export type HsmWorkflowPack = {
  key: string;
  label: string;
  default_risk: "low" | "medium" | "high" | string;
  automation_limit: string;
};

export type HsmOperatorInbox = {
  company_id: string;
  profile: HsmCompanyProfile;
  lanes: Array<{
    id: string;
    label: string;
    item_kinds: string[];
    sla?: string;
  }>;
  counts: {
    tasks: number;
    emails: number;
    failures: number;
    total: number;
  };
  items: Array<{
    kind: "task" | "email" | "failure" | string;
    id: string;
    title: string;
    state: string;
    priority: number;
    mailbox?: string;
    from_address?: string;
    body_text?: string;
    suggested_reply?: string | null;
    confidence?: number;
    [key: string]: JsonValue | undefined;
  }>;
};

export type HsmReflexQueueItem = {
  id: string;
  company_id: string;
  trace_id: string;
  proposed_skill_slug: string;
  proposed_name: string;
  proposed_description: string;
  proposed_body: string;
  proposed_by: string;
  source_outcome: string;
  error_taxonomy: JsonObject;
  skill_snapshot_slug?: string | null;
  skill_snapshot_body_hash?: string | null;
  re_run_task_id?: string | null;
  re_run_trace_id?: string | null;
  re_run_outcome?: string | null;
  re_run_at?: string | null;
  trace_task_id?: string | null;
  status: string;
  created_at: string;
  updated_at: string;
};
