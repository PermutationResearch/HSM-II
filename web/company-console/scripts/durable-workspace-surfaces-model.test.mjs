import test from "node:test";
import assert from "node:assert/strict";

import {
  buildNotificationSubscriptionPayload,
  buildRoutinePayload,
  taskAuthorityDecision,
} from "../app/lib/durable-workspace-surfaces.ts";

test("routine drafts map to the durable routine API contract", () => {
  assert.deepEqual(
    buildRoutinePayload({
      name: "PRD to execution",
      trigger: "schedule",
      action: "create_task",
      schedule: "business_daily_10_00",
      coalesceKey: "prd-to-execution",
      templateId: "prd-execution",
      outputContract: "company_os.company_workflow_plan.v1",
      binding: { scope: "routine", providerKey: "linear", envVar: "LINEAR_API_KEY" },
    }),
    {
      slug: "prd-to-execution",
      name: "PRD to execution",
      description: "Agent-loop routine prd-execution",
      schedule: { expression: "business_daily_10_00" },
      triggerConfig: { kind: "schedule" },
      env: { LINEAR_API_KEY: { credentialProviderKey: "linear" } },
      secrets: { scope: "routine", providerKey: "linear", envVar: "LINEAR_API_KEY" },
      coalescing: { key: "prd-to-execution" },
      actions: [{ type: "create_task", outputContract: "company_os.company_workflow_plan.v1" }],
    },
  );
});

test("notification channels map to durable trigger subscriptions", () => {
  assert.deepEqual(
    buildNotificationSubscriptionPayload({
      provider: "slack",
      target: "#company-os",
      event: "approval_required",
    }),
    {
      connector_key: "slack",
      provider_key: "slack",
      event_type: "approval_required",
      trigger_kind: "manual",
      action_type: "send_notification",
      action_payload: { target: "#company-os" },
    },
  );
});

test("task authority preview only trusts effective broad task delegations", () => {
  const delegations = [
    { grantee: "builder", action_scope: "company_os:tasks", status: "active", effective: true },
    { grantee: "retired", action_scope: "company_os:tasks", status: "active", effective: false },
    { grantee: "builder", action_scope: "company_os:memory", status: "active", effective: true },
  ];

  assert.equal(taskAuthorityDecision(delegations, "builder"), "allowed");
  assert.equal(taskAuthorityDecision(delegations, "retired"), "requires_human");
  assert.equal(taskAuthorityDecision(delegations, "unknown"), "requires_human");
});
