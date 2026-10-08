import assert from "node:assert/strict";
import test from "node:test";

import { parseAutomationFlows } from "../app/lib/automation-flow.ts";

/**
 * Boundary proof for the automation flow view model. The fixtures mirror the
 * `hsm.company_os.automation_flow.v1` body built by
 * `src/company_os/automation_flow.rs::build_flow`.
 */

const triggerFlow = {
  flow_id: "trigger:6b1f0e0e-0000-4000-8000-000000000001",
  stage: "delivery_failed",
  needs_attention: true,
  next_action: {
    kind: "inspect_outbox",
    label: "Read the outbox error and resend once the connector is healthy.",
    subject: { outbox_id: "6b1f0e0e-0000-4000-8000-0000000000aa" },
  },
  source: {
    kind: "trigger",
    receipt_id: "6b1f0e0e-0000-4000-8000-000000000001",
    received_at: "2026-10-08T06:00:00Z",
    subscription_id: "6b1f0e0e-0000-4000-8000-000000000002",
    trigger_kind: "schedule",
    action_type: "create_task",
    outcome: "success",
    error: null,
  },
  admission: {
    decision: "task_admitted",
    task_id: "6b1f0e0e-0000-4000-8000-000000000003",
    task: { id: "6b1f0e0e-0000-4000-8000-000000000003", title: "Nightly triage", state: "open", display_number: 7 },
  },
  run: {
    total: 2,
    latest: { id: "6b1f0e0e-0000-4000-8000-000000000004", status: "success", finished: true },
  },
  delivery: {
    total: 1,
    notice: null,
    outbound: [
      {
        id: "6b1f0e0e-0000-4000-8000-0000000000aa",
        status: "failed",
        platform: "slack",
        last_error: "channel_not_found",
      },
    ],
  },
};

const gatewayFlow = {
  flow_id: "gateway:6b1f0e0e-0000-4000-8000-000000000010",
  stage: "awaiting_run",
  needs_attention: true,
  next_action: { kind: "start_run", label: "Assign or check out the task so a worker runs it.", subject: {} },
  source: {
    kind: "gateway",
    receipt_id: "6b1f0e0e-0000-4000-8000-000000000010",
    received_at: "2026-10-08T07:00:00Z",
    platform: "discord",
    outcome: "admitted",
  },
  admission: { decision: "task_admitted", task: null },
  run: { total: 0, latest: null },
  delivery: { total: 0, notice: null, outbound: [] },
};

test("a trigger flow flattens receipt, task, run, and failed delivery", () => {
  const parsed = parseAutomationFlows({
    flows: [triggerFlow],
    stage_counts: { delivery_failed: 1 },
    page_full: false,
  });
  assert.equal(parsed.flows.length, 1);
  assert.deepEqual(parsed.flows[0], {
    flow_id: triggerFlow.flow_id,
    stage: "delivery_failed",
    needs_attention: true,
    next_action_label: "Read the outbox error and resend once the connector is healthy.",
    source_kind: "trigger",
    source_detail: "schedule",
    action_type: "create_task",
    received_at: "2026-10-08T06:00:00Z",
    source_error: null,
    task_title: "Nightly triage",
    task_state: "open",
    run_status: "success",
    run_total: 2,
    delivery_platform: "slack",
    delivery_status: "failed",
    delivery_error: "channel_not_found",
    notice_status: null,
  });
  assert.deepEqual(parsed.stage_counts, { delivery_failed: 1 });
});

test("a gateway flow reports its platform as the source detail", () => {
  const [flow] = parseAutomationFlows({ flows: [gatewayFlow] }).flows;
  assert.equal(flow.source_kind, "gateway");
  assert.equal(flow.source_detail, "discord");
  assert.equal(flow.run_status, null);
  assert.equal(flow.delivery_status, null);
});

test("rows outside the v1 contract are dropped, not guessed", () => {
  const parsed = parseAutomationFlows({
    flows: [
      { ...gatewayFlow, stage: "teleported" },
      { ...gatewayFlow, source: { ...gatewayFlow.source, kind: "cron" } },
      { ...gatewayFlow, flow_id: "" },
      "not a row",
      gatewayFlow,
    ],
    stage_counts: { teleported: 3, awaiting_run: "1", running: 2 },
  });
  assert.equal(parsed.flows.length, 1, "only the well-formed row survives");
  assert.deepEqual(parsed.stage_counts, { running: 2 });
  assert.equal(parsed.page_full, false);
});
