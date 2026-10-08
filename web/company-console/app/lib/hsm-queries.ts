import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { getConsoleApiBase } from "./console-api-base";
import { companyOsUrl } from "./company-api-url";
import { getErrorMessage, readJsonObject } from "./hsm-query-utils";
import { asArray, asObject } from "./runtime-contract";
import { parseAutomationFlows, type HsmAutomationFlows } from "./automation-flow";
import {
  isBooleanValue,
  isNumberValue,
  isStringValue,
  type JsonObject,
  type JsonValue,
} from "./json-value";
import type {
  HsmAgentInventory,
  HsmCompanyAgentRow,
  HsmCompanyCredential,
  HsmBrowserProviderStatus,
  HsmMemoryArtifact,
  HsmMemoryInspect,
  HsmCompanyRow,
  HsmCompanyOpsOverview,
  HsmCompanyConnector,
  HsmCompanyProfile,
  HsmConnectorTemplate,
  HsmConnectorAccount,
  HsmConnectorAccountAgentGrant,
  HsmConnectorAccountAgentGrantResponse,
  HsmConnectorCatalogResponse,
  HsmConnectorSession,
  HsmConnectorSessionTemplate,
  HsmReflexQueueItem,
  HsmTriggerSubscription,
  HsmTriggerDelivery,
  HsmExecutorStatus,
  HsmEmailOperatorQueueItem,
  HsmGoalRow,
  HsmIntelligenceSummary,
  HsmSelfImprovementProposal,
  HsmSelfImprovementSummary,
  HsmStorePromotion,
  HsmIssueLabelRow,
  HsmProjectRow,
  HsmSkillBankEntry,
  HsmThreadSession,
  HsmWorkflowPack,
  HsmOperatorInbox,
  HsmSpendSummaryRow,
  HsmTaskRow,
  HsmMissionControlSummary,
  HsmAdmissionControl,
  HsmAdmissionCoordination,
  HsmAdmissionLeaseConflicts,
  HsmAdmissionSelection,
  HsmAdmissionClaims,
  HsmAdmissionMemoryEvidence,
  HsmAdmissionOverrides,
  HsmAdmissionOverrideReceipt,
  HsmAdmissionOverrideInput,
  HsmAdmissionOverrideRollbackInput,
  HsmAdmissionPolicyInput,
  HsmAdmissionPolicyPreview,
  HsmCompanyHealth,
  HsmSetupReadiness,
  HsmSetupReadinessCheck,
} from "./hsm-api-types";

export function getApiBase(): string {
  return getConsoleApiBase();
}

/** Values that can arrive from a decoded JSON boundary, including parsed domain rows. */
type BoundaryValue =
  | JsonValue
  | HsmAgentInventory
  | HsmCompanyAgentRow
  | HsmCompanyCredential
  | HsmBrowserProviderStatus
  | HsmMemoryArtifact
  | HsmMemoryInspect
  | HsmCompanyRow
  | HsmCompanyOpsOverview
  | HsmCompanyConnector
  | HsmCompanyProfile
  | HsmConnectorTemplate
  | HsmConnectorAccount
  | HsmConnectorAccountAgentGrant
  | HsmConnectorAccountAgentGrantResponse["agents"][number]
  | HsmConnectorAccountAgentGrantResponse
  | HsmConnectorCatalogResponse
  | HsmConnectorSession
  | HsmConnectorSessionTemplate
  | HsmReflexQueueItem
  | HsmTriggerSubscription
  | HsmTriggerDelivery
  | HsmExecutorStatus
  | HsmEmailOperatorQueueItem
  | HsmGoalRow
  | HsmIntelligenceSummary
  | HsmSelfImprovementProposal
  | HsmSelfImprovementSummary
  | HsmStorePromotion
  | HsmIssueLabelRow
  | HsmProjectRow
  | HsmSkillBankEntry
  | HsmThreadSession
  | HsmOperatorThreadResponse
  | HsmWorkflowPack
  | HsmOperatorInbox
  | HsmSpendSummaryRow
  | HsmTaskRow
  | HsmMissionControlSummary
  | HsmAdmissionControl
  | HsmAdmissionCoordination
  | HsmAdmissionLeaseConflicts
  | HsmAdmissionSelection
  | HsmAdmissionClaims
  | HsmAdmissionMemoryEvidence
  | HsmAdmissionOverrides
  | HsmAdmissionOverrideReceipt
  | HsmAdmissionPolicyPreview
  | HsmAdmissionPolicyConfirmation
  | HsmSetupReadiness
  | HsmSetupReadinessCheck;
type JsonGuard<T extends BoundaryValue> = (value: BoundaryValue) => value is T;

function hasStringFields(value: BoundaryValue, fields: readonly string[]): value is JsonObject {
  const object = asObject(value);
  return object !== null && fields.every((field) => isStringValue(object[field]));
}

function hasNumberFields(value: BoundaryValue, fields: readonly string[]): value is JsonObject {
  const object = asObject(value);
  return object !== null && fields.every((field) => isNumberValue(object[field]));
}

function hasBooleanFields(value: BoundaryValue, fields: readonly string[]): value is JsonObject {
  const object = asObject(value);
  return object !== null && fields.every((field) => isBooleanValue(object[field]));
}

function hasArrayFields(value: BoundaryValue, fields: readonly string[]): value is JsonObject {
  const object = asObject(value);
  return object !== null && fields.every((field) => Array.isArray(object[field]));
}

function hasStringArrayFields(value: BoundaryValue, fields: readonly string[]): value is JsonObject {
  const object = asObject(value);
  return (
    object !== null &&
    fields.every(
      (field) =>
        Array.isArray(object[field]) &&
        object[field].every((item) => isStringValue(item)),
    )
  );
}

function hasObjectFields(value: BoundaryValue, fields: readonly string[]): value is JsonObject {
  const object = asObject(value);
  return object !== null && fields.every((field) => asObject(object[field]) !== null);
}

function hasSchema(value: BoundaryValue, schema: string): value is JsonObject {
  const object = asObject(value);
  return object !== null && object.schema === schema;
}

function isJsonObjectValue(value: BoundaryValue): value is JsonObject {
  return asObject(value) !== null;
}

function parseArray<T extends BoundaryValue>(input: JsonValue, guard: JsonGuard<T>): T[] {
  if (!Array.isArray(input)) return [];
  const parsed: T[] = [];
  for (const value of input) {
    if (guard(value)) parsed.push(value);
  }
  return parsed;
}

function parseObject<T extends BoundaryValue>(input: JsonValue, guard: JsonGuard<T>): T | null {
  return guard(input) ? input : null;
}

function requireObject<T extends BoundaryValue>(
  input: JsonValue,
  guard: JsonGuard<T>,
  label: string,
): T {
  const parsed = parseObject(input, guard);
  if (parsed === null) throw new Error(`invalid ${label} response`);
  return parsed;
}

function isHsmCompanyRow(value: BoundaryValue): value is HsmCompanyRow {
  return hasStringFields(value, ["id", "slug", "display_name", "created_at"]);
}

function isHsmTaskRow(value: BoundaryValue): value is HsmTaskRow {
  return hasStringFields(value, ["id", "title", "state"]);
}

function isHsmCompanyAgentRow(value: BoundaryValue): value is HsmCompanyAgentRow {
  return hasStringFields(value, ["id", "company_id", "name", "role", "status"]);
}

function isHsmSetupReadinessCheck(value: BoundaryValue): value is HsmSetupReadinessCheck {
  const object = asObject(value);
  if (object === null) return false;
  const id = object.id;
  const status = object.status;
  const observedAt = object.observed_at;
  const freshUntil = object.fresh_until;
  return (
    isStringValue(id) && ["api", "model", "worker", "mcp", "desktop"].includes(id) &&
    isBooleanValue(object.required) &&
    isStringValue(status) &&
    ["ready", "failed", "stale", "not_observed", "not_configured"].includes(status) &&
    (observedAt === null || isStringValue(observedAt)) &&
    (freshUntil === null || isStringValue(freshUntil)) &&
    asObject(object.evidence) !== null
  );
}

function isHsmSetupReadiness(value: BoundaryValue): value is HsmSetupReadiness {
  const object = asObject(value);
  const overall = object ? asObject(object.overall) : null;
  return (
    object !== null &&
    object.schema === "company_os.setup_readiness.v1" &&
    isStringValue(object.company_id) &&
    isStringValue(object.observed_at) &&
    overall !== null &&
    (overall.status === "ready" || overall.status === "blocked") &&
    isBooleanValue(overall.ready) &&
    Array.isArray(object.checks) &&
    object.checks.every(isHsmSetupReadinessCheck) &&
    Array.isArray(object.next_actions) &&
    object.next_actions.every(isStringValue)
  );
}

function isHsmAgentInventory(value: BoundaryValue): value is HsmAgentInventory {
  return (
    hasObjectFields(value, ["agent"]) &&
    hasStringArrayFields(value, ["roster_skill_refs", "unresolved_skill_refs"]) &&
    hasArrayFields(value, ["skills_linked", "company_skills_catalog", "instruction_markdown_files"]) &&
    hasBooleanFields(value, ["hsmii_home_configured"])
  );
}

function isHsmSpendSummaryRow(value: BoundaryValue): value is HsmSpendSummaryRow {
  return (
    hasStringFields(value, ["company_id"]) &&
    hasNumberFields(value, ["total_usd"]) &&
    hasArrayFields(value, ["by_kind"])
  );
}

function isHsmGoalRow(value: BoundaryValue): value is HsmGoalRow {
  return hasStringFields(value, ["id", "company_id", "title", "status", "created_at"]);
}

function isHsmProjectRow(value: BoundaryValue): value is HsmProjectRow {
  return (
    hasStringFields(value, ["id", "company_id", "title", "status", "created_at", "updated_at"]) &&
    hasNumberFields(value, ["sort_order"])
  );
}

function isHsmIssueLabelRow(value: BoundaryValue): value is HsmIssueLabelRow {
  return (
    hasStringFields(value, ["id", "company_id", "slug", "display_name", "created_at", "updated_at"]) &&
    hasNumberFields(value, ["sort_order"])
  );
}

function isHsmOperatorThreadResponse(value: BoundaryValue): value is HsmOperatorThreadResponse {
  return (
    hasStringFields(value, ["agent_id", "agent_name", "compact_digest"]) &&
    hasNumberFields(value, ["total_tasks"])
  );
}

function isHsmIntelligenceSummary(value: BoundaryValue): value is HsmIntelligenceSummary {
  return (
    hasStringFields(value, ["company_id", "source"]) &&
    hasObjectFields(value, ["goals", "tasks", "workforce", "spend"]) &&
    hasArrayFields(value, ["workflow_feed"])
  );
}

function isHsmSelfImprovementSummary(value: BoundaryValue): value is HsmSelfImprovementSummary {
  return hasNumberFields(value, [
    "total_failures_7d",
    "repeat_failure_rate_7d",
    "first_pass_success_rate_7d",
    "proposals_created_7d",
    "proposals_applied_7d",
    "rollback_rate_7d",
  ]);
}

function isHsmSelfImprovementProposal(value: BoundaryValue): value is HsmSelfImprovementProposal {
  return hasStringFields(value, [
    "id",
    "proposal_type",
    "target_surface",
    "patch_kind",
    "rationale",
    "status",
    "created_at",
  ]) && hasBooleanFields(value, ["auto_apply_eligible"]);
}

function isHsmStorePromotion(value: BoundaryValue): value is HsmStorePromotion {
  return (
    hasStringFields(value, [
      "id",
      "company_id",
      "source_store",
      "source_id",
      "target_table",
      "promoted_by",
      "status",
      "created_at",
    ]) && hasObjectFields(value, ["source_snapshot"])
  );
}

function isHsmMemoryArtifact(value: BoundaryValue): value is HsmMemoryArtifact {
  return (
    hasStringFields(value, ["id", "company_id", "media_type", "source_type", "extraction_status", "created_at", "updated_at"]) &&
    hasNumberFields(value, ["retry_count"]) &&
    hasBooleanFields(value, ["contains_pii"])
  );
}

function isHsmMemoryInspect(value: BoundaryValue): value is HsmMemoryInspect {
  return (
    hasObjectFields(value, ["memory"]) &&
    hasArrayFields(value, ["artifacts", "chunks", "lineage"])
  );
}

function isHsmCompanyCredential(value: BoundaryValue): value is HsmCompanyCredential {
  return hasStringFields(value, [
    "id",
    "company_id",
    "provider_key",
    "label",
    "masked_preview",
    "status",
    "created_at",
    "updated_at",
  ]);
}

function isHsmSkillBankEntry(value: BoundaryValue): value is HsmSkillBankEntry {
  return hasStringFields(value, ["slug", "name", "description"]);
}

function isHsmBrowserProviderStatus(value: BoundaryValue): value is HsmBrowserProviderStatus {
  return (
    hasStringFields(value, ["key", "label", "kind", "api_base"]) &&
    hasBooleanFields(value, ["configured"])
  );
}

function isHsmThreadSession(value: BoundaryValue): value is HsmThreadSession {
  return (
    hasStringFields(value, ["id", "company_id", "session_key", "title", "created_at", "updated_at"]) &&
    hasStringArrayFields(value, ["participants"]) &&
    hasObjectFields(value, ["state"]) &&
    hasBooleanFields(value, ["is_active"])
  );
}

function isHsmCompanyOpsOverview(value: BoundaryValue): value is HsmCompanyOpsOverview {
  return (
    hasObjectFields(value, ["company", "ops_config", "overview", "spend", "audit", "integration_status"]) &&
    hasArrayFields(value, ["governance_recent"])
  );
}

function isHsmCompanyConnector(value: BoundaryValue): value is HsmCompanyConnector {
  return (
    hasStringFields(value, [
      "id",
      "company_id",
      "connector_key",
      "label",
      "provider_key",
      "auth_mode",
      "status",
      "created_at",
      "updated_at",
    ]) && hasObjectFields(value, ["policy", "metadata"])
  );
}

function isHsmConnectorTemplate(value: BoundaryValue): value is HsmConnectorTemplate {
  return hasStringFields(value, ["key", "label", "category", "provider_key", "auth_mode"]);
}

function isHsmEmailOperatorQueueItem(value: BoundaryValue): value is HsmEmailOperatorQueueItem {
  return (
    hasStringFields(value, [
      "id",
      "company_id",
      "mailbox",
      "from_address",
      "subject",
      "body_text",
      "status",
      "created_at",
      "updated_at",
    ]) && hasObjectFields(value, ["metadata"])
  );
}

function isHsmCompanyProfile(value: BoundaryValue): value is HsmCompanyProfile {
  return (
    hasStringFields(value, [
      "company_id",
      "industry",
      "business_model",
      "compliance_level",
      "size_tier",
      "profile_source",
      "created_at",
      "updated_at",
    ]) &&
    hasBooleanFields(value, ["inferred"]) &&
    hasObjectFields(value, ["metadata"])
  );
}

function isHsmWorkflowPack(value: BoundaryValue): value is HsmWorkflowPack {
  return hasStringFields(value, ["key", "label", "default_risk", "automation_limit"]);
}

function isHsmOperatorInbox(value: BoundaryValue): value is HsmOperatorInbox {
  return (
    hasStringFields(value, ["company_id"]) &&
    hasObjectFields(value, ["profile", "counts"]) &&
    hasArrayFields(value, ["lanes", "items"])
  );
}

function isHsmMissionControlSummary(value: BoundaryValue): value is HsmMissionControlSummary {
  return hasObjectFields(value, ["ops"]) && hasArrayFields(value, ["kpis"]);
}

function isHsmAdmissionControl(value: BoundaryValue): value is HsmAdmissionControl {
  return (
    hasSchema(value, "company_os.admission_control.v1") &&
    hasStringFields(value, ["companyId", "generatedAt", "agentRef", "authority"]) &&
    hasObjectFields(value, ["policy", "summary"]) &&
    hasArrayFields(value, ["decisions"])
  );
}

function isHsmAdmissionLeaseConflicts(value: BoundaryValue): value is HsmAdmissionLeaseConflicts {
  return (
    hasSchema(value, "company_os.admission_lease_conflicts.v1") &&
    hasArrayFields(value, ["active_exclusive", "recent_conflicts"]) &&
    hasBooleanFields(value, ["truncated"])
  );
}

function isHsmAdmissionCoordination(value: BoundaryValue): value is HsmAdmissionCoordination {
  return (
    hasSchema(value, "company_os.admission_coordination.v1") &&
    hasNumberFields(value, ["window_hours", "ack_deadline_minutes"]) &&
    hasBooleanFields(value, ["truncated"]) &&
    hasArrayFields(value, ["channels"])
  );
}

function isHsmAdmissionSelection(value: BoundaryValue): value is HsmAdmissionSelection {
  return (
    hasSchema(value, "company_os.admission_selection.v1") &&
    hasNumberFields(value, ["window_hours"]) &&
    hasBooleanFields(value, ["truncated"]) &&
    hasArrayFields(value, ["decisions"])
  );
}

function isHsmAdmissionClaims(value: BoundaryValue): value is HsmAdmissionClaims {
  return (
    hasSchema(value, "company_os.admission_claims.v1") &&
    hasNumberFields(value, ["window_hours"]) &&
    hasBooleanFields(value, ["truncated"]) &&
    hasArrayFields(value, ["claims"])
  );
}

function isHsmAdmissionMemoryEvidence(value: BoundaryValue): value is HsmAdmissionMemoryEvidence {
  return (
    hasSchema(value, "company_os.admission_memory_evidence.v1") &&
    hasNumberFields(value, ["window_hours"]) &&
    hasBooleanFields(value, ["truncated"]) &&
    hasArrayFields(value, ["evidence"])
  );
}

function isHsmAdmissionOverrides(value: BoundaryValue): value is HsmAdmissionOverrides {
  return (
    hasSchema(value, "company_os.admission_overrides.v1") &&
    hasNumberFields(value, ["window_hours"]) &&
    hasBooleanFields(value, ["truncated"]) &&
    hasStringFields(value, ["authority"]) &&
    hasArrayFields(value, ["effective", "ledger"])
  );
}

function isHsmAdmissionOverrideReceipt(value: BoundaryValue): value is HsmAdmissionOverrideReceipt {
  const object = asObject(value);
  return (
    hasSchema(value, "company_os.admission_override_receipt.v1") &&
    hasStringFields(value, ["receiptId", "taskId", "action"]) &&
    hasBooleanFields(value, ["held"]) &&
    object !== null &&
    (object.action === "hold" || object.action === "release" || object.action === "rollback")
  );
}

function isHsmAdmissionPolicyPreview(value: BoundaryValue): value is HsmAdmissionPolicyPreview {
  return (
    hasSchema(value, "company_os.admission_policy_preview.v1") &&
    hasBooleanFields(value, ["advisoryOnly"]) &&
    hasNumberFields(value, ["recommendationsEvaluated", "receiptAndGateReady", "stillBlocked"]) &&
    hasObjectFields(value, ["before", "after"]) &&
    hasStringFields(value, ["note"])
  );
}

type HsmAdmissionPolicyConfirmation = {
  receiptId: string;
  policy: HsmAdmissionControl["policy"];
  impact: HsmAdmissionPolicyPreview;
};

function isHsmAdmissionPolicyConfirmation(
  value: BoundaryValue,
): value is HsmAdmissionPolicyConfirmation {
  return hasStringFields(value, ["receiptId"]) && hasObjectFields(value, ["policy", "impact"]);
}

function isHsmConnectorAccount(value: BoundaryValue): value is HsmConnectorAccount {
  return (
    hasStringFields(value, [
      "id",
      "company_id",
      "provider",
      "account_ref",
      "status",
      "created_at",
      "updated_at",
    ]) &&
    hasStringArrayFields(value, ["scopes"]) &&
    hasObjectFields(value, ["config_meta"])
  );
}

function isHsmConnectorAccountAgentGrant(value: BoundaryValue): value is HsmConnectorAccountAgentGrant {
  return hasStringFields(value, [
    "id",
    "agent_id",
    "agent_name",
    "agent_role",
    "status",
    "granted_at",
    "updated_at",
  ]) && hasNumberFields(value, ["revision"]);
}

function isHsmConnectorAccountAgentChoice(
  value: BoundaryValue,
): value is HsmConnectorAccountAgentGrantResponse["agents"][number] {
  return hasStringFields(value, ["id", "name", "role"]);
}

function isHsmConnectorAccountAgentGrantResponse(
  value: BoundaryValue,
): value is HsmConnectorAccountAgentGrantResponse {
  return (
    hasStringFields(value, ["account_id", "owner_membership_id"]) &&
    hasArrayFields(value, ["agents", "grants"])
  );
}

function isHsmConnectorCatalogResponse(value: BoundaryValue): value is HsmConnectorCatalogResponse {
  return hasArrayFields(value, ["templates"]) && hasObjectFields(value, ["summary"]);
}

function isHsmConnectorSession(value: BoundaryValue): value is HsmConnectorSession {
  return (
    hasStringFields(value, ["id", "company_id", "session_key", "status", "last_active_at", "created_at", "updated_at"]) &&
    hasArrayFields(value, ["linked_accounts", "preferred_connectors", "allowed_toolkits"]) &&
    hasObjectFields(value, ["context_meta"])
  );
}

function isHsmConnectorSessionTemplate(value: BoundaryValue): value is HsmConnectorSessionTemplate {
  return (
    hasStringFields(value, ["company_id", "role_key", "created_at", "updated_at"]) &&
    hasArrayFields(value, ["linked_accounts", "preferred_connectors", "allowed_toolkits"]) &&
    hasObjectFields(value, ["context_meta"])
  );
}

function isHsmTriggerSubscription(value: BoundaryValue): value is HsmTriggerSubscription {
  return (
    hasStringFields(value, [
      "id",
      "company_id",
      "connector_key",
      "provider_key",
      "event_type",
      "trigger_kind",
      "action_type",
      "status",
      "created_at",
      "updated_at",
    ]) && hasObjectFields(value, ["filter_spec", "action_payload"])
  );
}

function isHsmTriggerDelivery(value: BoundaryValue): value is HsmTriggerDelivery {
  return (
    hasStringFields(value, ["id", "company_id", "subscription_id", "outcome", "created_at"]) &&
    hasObjectFields(value, ["detail"])
  );
}

function isHsmExecutorStatus(value: BoundaryValue): value is HsmExecutorStatus {
  return hasStringFields(value, ["url"]) && hasBooleanFields(value, ["running"]);
}

function isHsmReflexQueueItem(value: BoundaryValue): value is HsmReflexQueueItem {
  return (
    hasStringFields(value, [
      "id",
      "company_id",
      "trace_id",
      "proposed_skill_slug",
      "proposed_name",
      "proposed_description",
      "proposed_body",
      "proposed_by",
      "source_outcome",
      "status",
      "created_at",
      "updated_at",
    ]) && hasObjectFields(value, ["error_taxonomy"])
  );
}

function parseStringArrayMap(input: JsonValue): Record<string, string[]> {
  const object = asObject(input);
  if (object === null) return {};
  const entries: Array<[string, string[]]> = [];
  for (const [key, value] of Object.entries(object)) {
    const values: string[] = [];
    if (Array.isArray(value)) {
      for (const item of value) {
        if (isStringValue(item)) values.push(item);
      }
    }
    entries.push([key, values]);
  }
  return Object.fromEntries(entries);
}

export function useCompanyHealth(apiBase: string) {
  const url =
    apiBase.length > 0
      ? `${apiBase}/api/company/health`
      : "/api/company/health";
  return useQuery({
    queryKey: ["hsm", "health", apiBase],
    queryFn: async () => {
      const r = await fetch(url);
      const body = await readJsonObject(r);
      const agentRuntime = asObject(body.agent_runtime);
      const worker = asObject(agentRuntime?.worker);
      const modelGateway = asObject(body.model_gateway);
      const health = {
        http_status: r.status,
        error: isStringValue(body.error) ? body.error : undefined,
        detail: isStringValue(body.detail) ? body.detail : undefined,
        upstream: isStringValue(body.upstream) ? body.upstream : undefined,
        agent_runtime: agentRuntime
          ? {
              worker: worker
                ? {
                    primary_provider:
                      isStringValue(worker.primary_provider) ? worker.primary_provider : undefined,
                    default_llm_model:
                      isStringValue(worker.default_llm_model) ? worker.default_llm_model : undefined,
                    execute_worker:
                      isBooleanValue(worker.execute_worker) ? worker.execute_worker : undefined,
                    llm_providers: asArray(worker.llm_providers).filter(
                      (provider): provider is string => isStringValue(provider),
                    ),
                  }
                : undefined,
            }
          : undefined,
        model_gateway: modelGateway
          ? {
              openrouter_platform_key_configured:
                isBooleanValue(modelGateway.openrouter_platform_key_configured)
                  ? modelGateway.openrouter_platform_key_configured
                  : undefined,
              active_gateway_scope:
                isStringValue(modelGateway.active_gateway_scope) || modelGateway.active_gateway_scope === null
                  ? modelGateway.active_gateway_scope
                  : undefined,
            }
          : undefined,
        postgres_configured:
          isBooleanValue(body.postgres_configured) ? body.postgres_configured : undefined,
        postgres_ok: isBooleanValue(body.postgres_ok) ? body.postgres_ok : undefined,
      } satisfies HsmCompanyHealth;
      if (!r.ok) {
        const message = getErrorMessage(body, `health ${r.status}`);
        throw Object.assign(new Error(message), { health });
      }
      return health;
    },
  });
}

export function useCompanies(apiBase: string) {
  return useQuery({
    queryKey: ["hsm", "companies", apiBase],
    // A missing operator cookie is an authentication state, not a transient
    // upstream failure. Retrying it keeps the shell stuck on “Loading…”.
    retry: false,
    queryFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies`);
      const j = await readJsonObject(r);
      if (!r.ok) {
        throw new Error(getErrorMessage(j, `companies ${r.status}`));
      }
      return parseArray(j.companies, isHsmCompanyRow);
    },
  });
}

export function useCompanyTasks(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "tasks", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/tasks`);
      const j = await readJsonObject(r);
      if (!r.ok) {
        throw new Error(getErrorMessage(j, `tasks ${r.status}`));
      }
      return parseArray(j.tasks, isHsmTaskRow);
    },
    enabled: !!companyId,
  });
}

export function useTaskQueue(apiBase: string, companyId: string | null, view?: string) {
  return useQuery({
    queryKey: ["hsm", "task-queue", apiBase, companyId, view ?? "all"],
    queryFn: async () => {
      const qs = new URLSearchParams();
      if (view?.trim()) qs.set("view", view.trim());
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/tasks/queue?${qs.toString()}`),
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `task queue ${r.status}`));
      return parseArray(j.tasks, isHsmTaskRow);
    },
    enabled: !!companyId,
    refetchInterval: 15_000,
  });
}

export function useCompanyAgents(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "agents", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/agents`);
      const j = await readJsonObject(r);
      if (!r.ok) {
        throw new Error(getErrorMessage(j, `agents ${r.status}`));
      }
      return parseArray(j.agents, isHsmCompanyAgentRow);
    },
    enabled: !!companyId,
  });
}

export function useSetupReadiness(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "setup-readiness", apiBase, companyId],
    queryFn: async () => {
      if (!companyId) throw new Error("missing company");
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/setup-readiness`),
        { cache: "no-store" },
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `setup readiness ${r.status}`));
      return requireObject(j, isHsmSetupReadiness, "setup readiness");
    },
    enabled: Boolean(companyId),
    staleTime: 5_000,
    refetchInterval: 15_000,
    retry: false,
  });
}

export function useAgentInventory(apiBase: string, companyId: string | null, agentId: string | null) {
  return useQuery({
    queryKey: ["hsm", "agent-inventory", apiBase, companyId, agentId],
    queryFn: async () => {
      if (!companyId || !agentId) throw new Error("missing company or agent");
      const url = companyOsUrl(
        apiBase,
        `/api/company/companies/${companyId}/agents/${agentId}/inventory`,
      );
      const r = await fetch(url);
      const text = await r.text();
      let j: JsonObject = {};
      try {
        j = asObject(text ? JSON.parse(text) : {}) ?? {};
      } catch {
        j = {};
      }
      if (!r.ok) {
        const errBody = isStringValue(j.error) ? j.error.trim() : "";
        if (r.status === 404 && !errBody) {
          throw new Error(
            "Inventory API missing on this server (empty 404). Rebuild and restart hsm_console from the repo: `cargo run -p hyper-stigmergy --bin hsm_console -- --port 3847` so GET …/agents/:agentId/inventory exists. Ensure HSM_CONSOLE_URL (Next proxy) and NEXT_PUBLIC_API_BASE point at that process.",
          );
        }
        if (errBody) throw new Error(errBody);
        throw new Error(`inventory ${r.status}`);
      }
      return requireObject(j, isHsmAgentInventory, "agent inventory");
    },
    enabled: !!companyId && !!agentId,
  });
}

export function useCompanySpendSummary(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "spend", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/spend/summary`);
      const j = await readJsonObject(r);
      if (!r.ok) {
        throw new Error(getErrorMessage(j, `spend ${r.status}`));
      }
      return requireObject(j, isHsmSpendSummaryRow, "spend summary");
    },
    enabled: !!companyId,
  });
}

export function useCompanyGoals(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "goals", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/goals`);
      const j = await readJsonObject(r);
      if (!r.ok) {
        throw new Error(getErrorMessage(j, `goals ${r.status}`));
      }
      return parseArray(j.goals, isHsmGoalRow);
    },
    enabled: !!companyId,
  });
}

export function useCompanyProjects(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "projects", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/projects`));
      const j = await readJsonObject(r);
      if (r.status === 404) {
        return parseArray([], isHsmProjectRow);
      }
      if (!r.ok) {
        throw new Error(getErrorMessage(j, `projects ${r.status}`));
      }
      return parseArray(j.projects, isHsmProjectRow);
    },
    enabled: !!companyId,
    retry: false,
  });
}

export function useCompanyIssueLabels(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "issue-labels", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/issue-labels`));
      const j = await readJsonObject(r);
      if (r.status === 404) {
        return parseArray([], isHsmIssueLabelRow);
      }
      if (!r.ok) {
        throw new Error(getErrorMessage(j, `issue-labels ${r.status}`));
      }
      return parseArray(j.labels, isHsmIssueLabelRow);
    },
    enabled: !!companyId,
    retry: false,
  });
}

/** GET …/agents/:id/operator-thread — stigmergic operator notes + compact digest */
export type HsmOperatorThreadResponse = {
  agent_id: string;
  agent_name: string;
  total_tasks: number;
  compact_digest: string;
  tasks?: unknown[];
  notes_flat?: { task_id?: string; task_title?: string; note?: unknown }[];
};

export function useAgentOperatorThread(apiBase: string, companyId: string | null, agentId: string | null) {
  return useQuery({
    queryKey: ["hsm", "operator-thread", apiBase, companyId, agentId],
    queryFn: async () => {
      if (!companyId || !agentId) throw new Error("missing company or agent");
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/agents/${agentId}/operator-thread`),
      );
      const j = await readJsonObject(r);
      if (!r.ok) {
        throw new Error(getErrorMessage(j, `operator-thread ${r.status}`));
      }
      return requireObject(j, isHsmOperatorThreadResponse, "operator thread");
    },
    enabled: !!companyId && !!agentId,
  });
}

export function useCompanyIntelligenceSummary(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "intelligence", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/intelligence/summary`);
      const j = await readJsonObject(r);
      if (!r.ok) {
        throw new Error(getErrorMessage(j, `intelligence ${r.status}`));
      }
      return requireObject(j, isHsmIntelligenceSummary, "intelligence summary");
    },
    enabled: !!companyId,
    refetchInterval: 15_000,
  });
}

export function useSelfImprovementSummary(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "self-improvement", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/self-improvement/summary`);
      const j = await readJsonObject(r);
      if (!r.ok) {
        throw new Error(getErrorMessage(j, `self-improvement ${r.status}`));
      }
      const summary = parseObject(j.summary, isHsmSelfImprovementSummary);
      return (
        summary ?? {
          total_failures_7d: 0,
          repeat_failure_rate_7d: 0,
          first_pass_success_rate_7d: 1,
          proposals_created_7d: 0,
          proposals_applied_7d: 0,
          rollback_rate_7d: 0,
          avg_recovery_hours_7d: null,
        }
      );
    },
    enabled: !!companyId,
    refetchInterval: 30_000,
  });
}

export function useSelfImprovementProposals(
  apiBase: string,
  companyId: string | null,
  status?: string,
) {
  return useQuery({
    queryKey: ["hsm", "self-improvement-proposals", apiBase, companyId, status ?? ""],
    queryFn: async () => {
      const qs = new URLSearchParams();
      qs.set("limit", "120");
      if (status?.trim()) qs.set("status", status.trim());
      const r = await fetch(
        `${apiBase}/api/company/companies/${companyId}/self-improvement/proposals?${qs.toString()}`,
      );
      const j = await readJsonObject(r);
      if (!r.ok) {
        throw new Error(getErrorMessage(j, `self-improvement proposals ${r.status}`));
      }
      return parseArray(j.proposals, isHsmSelfImprovementProposal);
    },
    enabled: !!companyId,
    refetchInterval: 30_000,
  });
}

export function useStorePromotions(
  apiBase: string,
  companyId: string | null,
  sourceStore?: string,
) {
  return useQuery({
    queryKey: ["hsm", "store-promotions", apiBase, companyId, sourceStore ?? ""],
    queryFn: async () => {
      const qs = new URLSearchParams();
      qs.set("limit", "200");
      if (sourceStore?.trim()) qs.set("source_store", sourceStore.trim());
      const r = await fetch(
        `${apiBase}/api/company/companies/${companyId}/promotions?${qs.toString()}`,
      );
      const j = await readJsonObject(r);
      if (!r.ok) {
        throw new Error(getErrorMessage(j, `promotions ${r.status}`));
      }
      return parseArray(j.promotions, isHsmStorePromotion);
    },
    enabled: !!companyId,
    refetchInterval: 30_000,
  });
}

export function useMemoryArtifacts(
  apiBase: string,
  companyId: string | null,
  status?: string,
) {
  return useQuery({
    queryKey: ["hsm", "memory-artifacts", apiBase, companyId, status ?? ""],
    queryFn: async () => {
      const qs = new URLSearchParams();
      qs.set("limit", "80");
      if (status?.trim()) qs.set("status", status.trim());
      const r = await fetch(
        `${apiBase}/api/company/companies/${companyId}/memory/artifacts?${qs.toString()}`,
      );
      const j = await readJsonObject(r);
      if (!r.ok) {
        throw new Error(getErrorMessage(j, `memory artifacts ${r.status}`));
      }
      return parseArray(j.artifacts, isHsmMemoryArtifact);
    },
    enabled: !!companyId,
    refetchInterval: 15_000,
  });
}

export function useMemoryInspect(
  apiBase: string,
  companyId: string | null,
  memoryId: string | null,
) {
  return useQuery({
    queryKey: ["hsm", "memory-inspect", apiBase, companyId, memoryId],
    queryFn: async () => {
      if (!companyId || !memoryId) throw new Error("missing company or memory");
      const r = await fetch(
        `${apiBase}/api/company/companies/${companyId}/memory/${memoryId}/inspect`,
      );
      const j = await readJsonObject(r);
      if (!r.ok) {
        throw new Error(getErrorMessage(j, `memory inspect ${r.status}`));
      }
      return requireObject(j, isHsmMemoryInspect, "memory inspect");
    },
    enabled: !!companyId && !!memoryId,
  });
}

export function useCompanyCredentials(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "company-credentials", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/credentials`));
      const j = await readJsonObject(r);
      // Older backend builds may not expose credentials endpoints yet.
      if (r.status === 404) {
        return [];
      }
      if (!r.ok) {
        throw new Error(getErrorMessage(j, `credentials ${r.status}`));
      }
      return parseArray(j.credentials, isHsmCompanyCredential);
    },
    enabled: !!companyId,
  });
}

export function useSkillBank(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "skill-bank", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(
        `${apiBase}/api/company/companies/${companyId}/skills/bank?include_body=0&max_body_bytes=0`,
      );
      const j = await readJsonObject(r);
      if (!r.ok) {
        throw new Error(getErrorMessage(j, `skill-bank ${r.status}`));
      }
      return {
        current_skills: parseArray(j.current_skills, isHsmSkillBankEntry),
        recommended_skills: parseArray(j.recommended_skills, isHsmSkillBankEntry),
        connected_skill_refs: parseStringArrayMap(j.connected_skill_refs),
        active_agent_count: isNumberValue(j.active_agent_count) ? j.active_agent_count : 0,
      };
    },
    enabled: !!companyId,
  });
}

export async function fetchSkillBankEntry(
  apiBase: string,
  companyId: string,
  slug: string,
): Promise<HsmSkillBankEntry> {
  const q = new URLSearchParams({ slug });
  const r = await fetch(
    `${apiBase}/api/company/companies/${companyId}/skills/bank/entry?${q.toString()}`,
  );
  const j = await readJsonObject(r);
  if (!r.ok) {
    throw new Error(getErrorMessage(j, `skill-bank-entry ${r.status}`));
  }
  return requireObject(j.skill, isHsmSkillBankEntry, "skill bank entry");
}

export function useBrowserProviders(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "browser-providers", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/browser/providers`),
      );
      const j = await readJsonObject(r);
      if (r.status === 404) return parseArray([], isHsmBrowserProviderStatus);
      if (!r.ok) throw new Error(getErrorMessage(j, `browser providers ${r.status}`));
      return parseArray(j.providers, isHsmBrowserProviderStatus);
    },
    enabled: !!companyId,
  });
}

export function useThreadSessions(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "thread-sessions", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/thread-sessions`);
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `thread sessions ${r.status}`));
      return parseArray(j.sessions, isHsmThreadSession);
    },
    enabled: !!companyId,
  });
}

export function useCompanyOpsOverview(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "ops-overview", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/ops/overview`));
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `ops overview ${r.status}`));
      return requireObject(j, isHsmCompanyOpsOverview, "operations overview");
    },
    enabled: !!companyId,
    refetchInterval: 30_000,
  });
}

export function useCompanyConnectors(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "connectors", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/connectors`));
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `connectors ${r.status}`));
      return parseArray(j.connectors, isHsmCompanyConnector);
    },
    enabled: !!companyId,
  });
}

export function useConnectorTemplates(apiBase: string, category?: string, companyId?: string | null) {
  return useQuery({
    queryKey: ["hsm", "connector-templates", apiBase, category ?? "all", companyId ?? "none"],
    queryFn: async () => {
      const qs = new URLSearchParams();
      if (category?.trim()) qs.set("category", category.trim());
      if (companyId?.trim()) qs.set("company_id", companyId.trim());
      const r = await fetch(companyOsUrl(apiBase, `/api/company/connectors/templates?${qs.toString()}`));
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `connector templates ${r.status}`));
      return parseArray(j.templates, isHsmConnectorTemplate);
    },
  });
}

export function useEmailOperatorQueue(
  apiBase: string,
  companyId: string | null,
  status: string = "pending_approval",
) {
  return useQuery({
    queryKey: ["hsm", "email-operator-queue", apiBase, companyId, status],
    queryFn: async () => {
      const qs = new URLSearchParams();
      qs.set("status", status);
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/email/operator-queue?${qs.toString()}`),
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `email queue ${r.status}`));
      return parseArray(j.items, isHsmEmailOperatorQueueItem);
    },
    enabled: !!companyId,
    refetchInterval: 10_000,
  });
}

export function useCompanyProfile(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "company-profile", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/profile`));
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `profile ${r.status}`));
      return parseObject(j.profile, isHsmCompanyProfile);
    },
    enabled: !!companyId,
  });
}

export function useWorkflowPacks(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "workflow-packs", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/workflow-packs`));
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `workflow packs ${r.status}`));
      return parseArray(j.workflow_packs, isHsmWorkflowPack);
    },
    enabled: !!companyId,
  });
}

export function useOperatorInbox(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "operator-inbox", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/operator-inbox`));
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `operator inbox ${r.status}`));
      return requireObject(j, isHsmOperatorInbox, "operator inbox");
    },
    enabled: !!companyId,
    refetchInterval: 10_000,
  });
}

export function useMissionControl(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "mission-control", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/mission-control`));
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `mission-control ${r.status}`));
      return requireObject(j, isHsmMissionControlSummary, "mission control");
    },
    enabled: !!companyId,
    refetchInterval: 10_000,
  });
}

export function useAdmissionControl(apiBase: string, companyId: string | null, agentRef = "codex") {
  return useQuery({
    queryKey: ["hsm", "admission-control", apiBase, companyId, agentRef],
    queryFn: async () => {
      const query = new URLSearchParams({ agent_ref: agentRef });
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/admission-control?${query.toString()}`),
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `admission-control ${r.status}`));
      return requireObject(j, isHsmAdmissionControl, "admission control");
    },
    enabled: !!companyId && !!agentRef.trim(),
    refetchInterval: 10_000,
  });
}

export function useAdmissionLeaseConflicts(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "admission-lease-conflicts", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/admission-control/lease-conflicts`),
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `admission lease-conflicts ${r.status}`));
      return requireObject(j, isHsmAdmissionLeaseConflicts, "admission lease conflicts");
    },
    enabled: !!companyId,
    refetchInterval: 10_000,
  });
}

export function useAdmissionCoordinationEvidence(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "admission-coordination-evidence", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/admission-control/coordination-evidence`),
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `admission coordination-evidence ${r.status}`));
      return requireObject(j, isHsmAdmissionCoordination, "admission coordination evidence");
    },
    enabled: !!companyId,
    refetchInterval: 10_000,
  });
}

export function useAdmissionSelectionDecisions(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "admission-selection-decisions", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/admission-control/selection-decisions`),
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `admission selection-decisions ${r.status}`));
      return requireObject(j, isHsmAdmissionSelection, "admission selection decisions");
    },
    enabled: !!companyId,
    refetchInterval: 10_000,
  });
}

export function useAdmissionClaims(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "admission-claims", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/admission-control/claims`),
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `admission claims ${r.status}`));
      return requireObject(j, isHsmAdmissionClaims, "admission claims");
    },
    enabled: !!companyId,
    refetchInterval: 10_000,
  });
}

export function useAdmissionMemoryEvidence(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "admission-memory-evidence", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/admission-control/memory-evidence`),
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `admission memory-evidence ${r.status}`));
      return requireObject(j, isHsmAdmissionMemoryEvidence, "admission memory evidence");
    },
    enabled: !!companyId,
    refetchInterval: 10_000,
  });
}

export function useAdmissionOverrides(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "admission-overrides", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/admission-control/overrides`),
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `admission overrides ${r.status}`));
      return requireObject(j, isHsmAdmissionOverrides, "admission overrides");
    },
    enabled: !!companyId,
    refetchInterval: 10_000,
  });
}

/**
 * Both override mutations change what may be admitted, so they invalidate the
 * override ledger AND the admission read model, where a hold surfaces as the
 * `held` state. The principal token is never held by browser JavaScript: the
 * Console proxy attaches it from the HttpOnly session cookie.
 */
function invalidateAdmission(qc: ReturnType<typeof useQueryClient>, apiBase: string, companyId: string) {
  void qc.invalidateQueries({ queryKey: ["hsm", "admission-overrides", apiBase, companyId] });
  void qc.invalidateQueries({ queryKey: ["hsm", "admission-control", apiBase, companyId] });
}

export function useApplyAdmissionOverride(apiBase: string, companyId: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async (body: HsmAdmissionOverrideInput) => {
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/admission-control/overrides`),
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(body),
        },
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `admission override ${r.status}`));
      return requireObject(j, isHsmAdmissionOverrideReceipt, "admission override");
    },
    onSuccess: () => invalidateAdmission(qc, apiBase, companyId),
  });
}

export function useRollbackAdmissionOverride(apiBase: string, companyId: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async (body: HsmAdmissionOverrideRollbackInput) => {
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/admission-control/overrides/rollback`),
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(body),
        },
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `admission override rollback ${r.status}`));
      return requireObject(j, isHsmAdmissionOverrideReceipt, "admission override rollback");
    },
    onSuccess: () => invalidateAdmission(qc, apiBase, companyId),
  });
}

export function usePreviewAdmissionPolicy(apiBase: string, companyId: string) {
  return useMutation({
    mutationFn: async (body: HsmAdmissionPolicyInput) => {
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/admission-control/policy/preview`),
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(body),
        },
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `admission policy preview ${r.status}`));
      return requireObject(j, isHsmAdmissionPolicyPreview, "admission policy preview");
    },
  });
}

export function useConfirmAdmissionPolicy(apiBase: string, companyId: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async (body: HsmAdmissionPolicyInput) => {
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/admission-control/policy/confirm`),
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(body),
        },
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `admission policy confirm ${r.status}`));
      return requireObject(j, isHsmAdmissionPolicyConfirmation, "admission policy confirmation");
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ["hsm", "admission-control", apiBase, companyId] });
    },
  });
}

export function useConnectorAccounts(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "connector-accounts", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/connector-accounts`));
      const j = await readJsonObject(r);
      if (r.status === 404) return parseArray([], isHsmConnectorAccount);
      if (!r.ok) throw new Error(getErrorMessage(j, `connector-accounts ${r.status}`));
      return parseArray(j.accounts, isHsmConnectorAccount);
    },
    enabled: !!companyId,
  });
}

export function useConnectorAccountAgentGrants(
  apiBase: string,
  companyId: string,
  accountId: string | null,
) {
  return useQuery({
    queryKey: ["hsm", "connector-agent-grants", apiBase, companyId, accountId],
    queryFn: async () => {
      if (!accountId) throw new Error("missing connector account");
      const r = await fetch(
        companyOsUrl(
          apiBase,
          `/api/company/companies/${companyId}/connector-accounts/${encodeURIComponent(accountId)}/agent-grants`,
        ),
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `connector agent grants ${r.status}`));
      const response = requireObject(
        j,
        isHsmConnectorAccountAgentGrantResponse,
        "connector account grants",
      );
      return {
        ...response,
        agents: parseArray(response.agents, isHsmConnectorAccountAgentChoice),
        grants: parseArray(response.grants, isHsmConnectorAccountAgentGrant),
      };
    },
    enabled: !!companyId && !!accountId,
  });
}

export function useGrantConnectorAccountAgentMutation(apiBase: string, companyId: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async (args: { accountId: string; agentId: string }) => {
      const r = await fetch(
        companyOsUrl(
          apiBase,
          `/api/company/companies/${companyId}/connector-accounts/${encodeURIComponent(args.accountId)}/agent-grants`,
        ),
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ agent_id: args.agentId }),
        },
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `connector agent grant ${r.status}`));
      return j;
    },
    onSuccess: (_data, args) => {
      void qc.invalidateQueries({
        queryKey: ["hsm", "connector-agent-grants", apiBase, companyId, args.accountId],
      });
      void qc.invalidateQueries({ queryKey: ["hsm", "connector-accounts", apiBase, companyId] });
    },
  });
}

export function useRevokeConnectorAccountAgentMutation(apiBase: string, companyId: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async (args: { accountId: string; grantId: string }) => {
      const r = await fetch(
        companyOsUrl(
          apiBase,
          `/api/company/companies/${companyId}/connector-accounts/${encodeURIComponent(args.accountId)}/agent-grants/${encodeURIComponent(args.grantId)}`,
        ),
        { method: "DELETE" },
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `connector agent revoke ${r.status}`));
      return j;
    },
    onSuccess: (_data, args) => {
      void qc.invalidateQueries({
        queryKey: ["hsm", "connector-agent-grants", apiBase, companyId, args.accountId],
      });
      void qc.invalidateQueries({ queryKey: ["hsm", "connector-accounts", apiBase, companyId] });
    },
  });
}

export function useConnectorCatalog(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "connector-catalog", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/connectors/catalog`));
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `connectors/catalog ${r.status}`));
      return requireObject(j, isHsmConnectorCatalogResponse, "connector catalog");
    },
    enabled: !!companyId,
  });
}

export function useConnectorSessions(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "connector-sessions", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/connector-sessions`));
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `connector-sessions ${r.status}`));
      return parseArray(j.sessions, isHsmConnectorSession);
    },
    enabled: !!companyId,
  });
}

export function useConnectorSessionTemplates(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "connector-session-templates", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/connector-session-templates`),
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `connector-session-templates ${r.status}`));
      return parseArray(j.templates, isHsmConnectorSessionTemplate);
    },
    enabled: !!companyId,
  });
}

export function useTriggerSubscriptions(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "trigger-subscriptions", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/trigger-subscriptions`),
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `trigger-subscriptions ${r.status}`));
      return parseArray(j.subscriptions, isHsmTriggerSubscription);
    },
    enabled: !!companyId,
  });
}

export function useTriggerDeliveryLog(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "trigger-delivery-log", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/trigger-delivery-log?limit=80`),
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `trigger-delivery-log ${r.status}`));
      return parseArray(j.deliveries, isHsmTriggerDelivery);
    },
    enabled: !!companyId,
    refetchInterval: 15_000,
  });
}

/** Trigger and gateway receipts joined to their task, latest run, and outbound delivery. */
export function useAutomationFlows(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "automation-flows", apiBase, companyId],
    queryFn: async (): Promise<HsmAutomationFlows> => {
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/automation/flows?limit=50`),
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `automation/flows ${r.status}`));
      return parseAutomationFlows(j);
    },
    enabled: !!companyId,
    refetchInterval: 15_000,
  });
}

export function useDiscoverConnectorsMutation(apiBase: string, companyId: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async (body: JsonObject) => {
      const r = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/connectors/discover`), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
      });
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `connectors/discover ${r.status}`));
      return { results: parseArray(j.results, isJsonObjectValue) };
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ["hsm", "connector-catalog", apiBase, companyId] });
    },
  });
}

export function usePutConnectorAccountMutation(apiBase: string, companyId: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async (body: JsonObject) => {
      const r = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/connector-accounts`), {
        method: "PUT",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
      });
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `connector-accounts PUT ${r.status}`));
      return j;
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ["hsm", "connector-accounts", apiBase, companyId] });
    },
  });
}

export function usePutSessionTemplateMutation(apiBase: string, companyId: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async (args: { roleKey: string; body: JsonObject }) => {
      const r = await fetch(
        companyOsUrl(
          apiBase,
          `/api/company/companies/${companyId}/connector-session-templates/${encodeURIComponent(args.roleKey)}`,
        ),
        {
          method: "PUT",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(args.body),
        },
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `session template ${r.status}`));
      return j;
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ["hsm", "connector-session-templates", apiBase, companyId] });
    },
  });
}

export function useApplyRoleTemplateMutation(apiBase: string, companyId: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async (body: JsonObject) => {
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/connector-sessions/apply-role-template`),
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(body),
        },
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `apply-role-template ${r.status}`));
      return j;
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ["hsm", "connector-sessions", apiBase, companyId] });
    },
  });
}

export function useCreateTriggerSubscriptionMutation(apiBase: string, companyId: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async (body: JsonObject) => {
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/trigger-subscriptions`),
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(body),
        },
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `trigger-subscriptions POST ${r.status}`));
      return j;
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ["hsm", "trigger-subscriptions", apiBase, companyId] });
      void qc.invalidateQueries({ queryKey: ["hsm", "trigger-delivery-log", apiBase, companyId] });
    },
  });
}

export function useDeliverTriggerSubscriptionMutation(apiBase: string, companyId: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async (args: { subscriptionId: string; event?: JsonObject }) => {
      const r = await fetch(
        companyOsUrl(
          apiBase,
          `/api/company/companies/${companyId}/trigger-subscriptions/${args.subscriptionId}/deliver`,
        ),
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(args.event ? { event: args.event } : {}),
        },
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `trigger deliver ${r.status}`));
      return j;
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ["hsm", "trigger-subscriptions", apiBase, companyId] });
      void qc.invalidateQueries({ queryKey: ["hsm", "trigger-delivery-log", apiBase, companyId] });
      void qc.invalidateQueries({ queryKey: ["hsm", "tasks", apiBase, companyId] });
    },
  });
}

export function useExecutorStatus(apiBase: string, enabled = true) {
  return useQuery({
    queryKey: ["hsm", "executor-status", apiBase],
    queryFn: async () => {
      const r = await fetch(companyOsUrl(apiBase, "/api/company/connectors/executor/status"));
      const j = await readJsonObject(r);
      return requireObject(j, isHsmExecutorStatus, "executor status");
    },
    enabled,
    staleTime: 10_000,
    retry: false,
  });
}

export function useReflexQueue(apiBase: string, companyId: string | null, all = false) {
  return useQuery({
    queryKey: ["hsm", "reflex-queue", apiBase, companyId, all],
    queryFn: async () => {
      if (!companyId) return parseArray([], isHsmReflexQueueItem);
      const qs = all ? "?all=1" : "";
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/trace-skill-promotions/reflex-queue${qs}`),
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `reflex-queue ${r.status}`));
      return parseArray(j.reflex_queue, isHsmReflexQueueItem);
    },
    enabled: Boolean(companyId),
    refetchInterval: 8000,
  });
}

export function useReRunTraceSkillPromotionMutation(apiBase: string, companyId: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async (args: { promotionId: string; taskId: string; skillSlug?: string }) => {
      const r = await fetch(
        companyOsUrl(
          apiBase,
          `/api/company/companies/${companyId}/trace-skill-promotions/${args.promotionId}/re-run`,
        ),
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            task_id: args.taskId,
            skill_slug: args.skillSlug,
            actor: "reflex-console",
          }),
        },
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `reflex re-run ${r.status}`));
      return j;
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ["hsm", "reflex-queue", apiBase, companyId] });
    },
  });
}

export function useVerifyTraceSkillPromotionMutation(apiBase: string, companyId: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async (args: {
      promotionId: string;
      decision: "approve" | "reject";
      notes?: string;
      requireReRunSuccess?: boolean;
      regressionEvalRunId?: string;
    }) => {
      const r = await fetch(
        companyOsUrl(
          apiBase,
          `/api/company/companies/${companyId}/trace-skill-promotions/${args.promotionId}/verify`,
        ),
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            decision: args.decision,
            verifier: "reflex-console",
            notes: args.notes,
            require_re_run_success: args.requireReRunSuccess,
            regression_eval_run_id: args.regressionEvalRunId,
          }),
        },
      );
      const j = await readJsonObject(r);
      if (!r.ok) throw new Error(getErrorMessage(j, `trace-skill verify ${r.status}`));
      return j;
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ["hsm", "reflex-queue", apiBase, companyId] });
      void qc.invalidateQueries({ queryKey: ["hsm", "trace-skill-promotions", apiBase, companyId] });
    },
  });
}
