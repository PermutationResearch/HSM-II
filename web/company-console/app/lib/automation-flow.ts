/**
 * Console model for the Company OS automation flow
 * (`hsm.company_os.automation_flow.v1`, `src/company_os/automation_flow.rs`):
 * one trigger or gateway receipt followed through task admission, the latest
 * run, and outbound delivery. Rows are flattened here, at the fetch boundary,
 * so views render parsed fields only.
 */
import { isBooleanValue, isNumberValue, isStringValue, type JsonObject, type JsonValue } from "./json-value";
import { asObject } from "./runtime-contract";

export const AUTOMATION_FLOW_STAGES = [
  "receipt_failed",
  "delivery_failed",
  "run_failed",
  "task_missing",
  "awaiting_approval",
  "awaiting_operator",
  "awaiting_run",
  "delivery_untracked",
  "running",
  "delivery_pending",
  "delivered",
  "completed",
  "delivery_rejected",
  "quiet",
  "skipped",
] as const;

export type HsmAutomationFlowStage = (typeof AUTOMATION_FLOW_STAGES)[number];

/**
 * One `hsm.company_os.automation_flow.v1` row (trigger or gateway receipt, then
 * admission, latest run, and outbound delivery), flattened at the fetch boundary.
 */
export type HsmAutomationFlow = {
  flow_id: string;
  stage: HsmAutomationFlowStage;
  needs_attention: boolean;
  next_action_label: string | null;
  source_kind: "trigger" | "gateway";
  /** Trigger kind (`schedule`, `webhook`, ...) or gateway platform. */
  source_detail: string | null;
  action_type: string | null;
  received_at: string;
  source_error: string | null;
  task_title: string | null;
  task_state: string | null;
  run_status: string | null;
  run_total: number;
  delivery_platform: string | null;
  delivery_status: string | null;
  delivery_error: string | null;
  notice_status: string | null;
};

export type HsmAutomationFlows = {
  flows: HsmAutomationFlow[];
  stage_counts: Partial<Record<HsmAutomationFlowStage, number>>;
  page_full: boolean;
};

function optionalString(object: JsonObject | null, key: string): string | null {
  const value = object?.[key];
  return isStringValue(value) && value.length > 0 ? value : null;
}

function jsonArray(value: JsonValue | undefined): JsonValue[] {
  return Array.isArray(value) ? value : [];
}

function parseAutomationFlowStage(value: JsonValue | undefined): HsmAutomationFlowStage | null {
  return AUTOMATION_FLOW_STAGES.find((stage) => stage === value) ?? null;
}

/** Flatten one automation-flow row; rows that break the v1 contract are dropped. */
export function parseAutomationFlow(value: JsonValue): HsmAutomationFlow | null {
  const flow = asObject(value);
  const source = asObject(flow?.source);
  const admission = asObject(flow?.admission);
  const run = asObject(flow?.run);
  const delivery = asObject(flow?.delivery);
  const stage = parseAutomationFlowStage(flow?.stage);
  const flowId = optionalString(flow, "flow_id");
  const receivedAt = optionalString(source, "received_at");
  const sourceKind = source?.kind;
  if (!flow || !source || !stage || !flowId || !receivedAt) return null;
  if (sourceKind !== "trigger" && sourceKind !== "gateway") return null;
  const task = asObject(admission?.task);
  const latestRun = asObject(run?.latest);
  const outbound = jsonArray(delivery?.outbound);
  const latestOutbound = outbound.length > 0 ? asObject(outbound[0]) : null;
  const notice = asObject(delivery?.notice);
  const runTotal = run?.total;
  return {
    flow_id: flowId,
    stage,
    needs_attention: isBooleanValue(flow.needs_attention) && flow.needs_attention,
    next_action_label: optionalString(asObject(flow.next_action), "label"),
    source_kind: sourceKind,
    source_detail: optionalString(source, sourceKind === "trigger" ? "trigger_kind" : "platform"),
    action_type: optionalString(source, "action_type"),
    received_at: receivedAt,
    source_error: optionalString(source, "error"),
    task_title: optionalString(task, "title"),
    task_state: optionalString(task, "state"),
    run_status: optionalString(latestRun, "status"),
    run_total: isNumberValue(runTotal) ? runTotal : 0,
    delivery_platform: optionalString(latestOutbound, "platform"),
    delivery_status: optionalString(latestOutbound, "status"),
    delivery_error: optionalString(latestOutbound, "last_error"),
    notice_status: optionalString(notice, "status"),
  };
}

/** Parse one `GET .../automation/flows` body at the fetch boundary. */
export function parseAutomationFlows(body: JsonObject): HsmAutomationFlows {
  const flows: HsmAutomationFlow[] = [];
  for (const row of jsonArray(body.flows)) {
    const flow = parseAutomationFlow(row);
    if (flow) flows.push(flow);
  }
  const stageCounts: HsmAutomationFlows["stage_counts"] = {};
  for (const [key, count] of Object.entries(asObject(body.stage_counts) ?? {})) {
    const stage = parseAutomationFlowStage(key);
    if (stage && isNumberValue(count)) stageCounts[stage] = count;
  }
  return { flows, stage_counts: stageCounts, page_full: body.page_full === true };
}
