import test from "node:test";
import assert from "node:assert/strict";
import {
  buildGeneratedInstructionEvalCiReport,
  buildGeneratedInstructionRegressionSuite,
  buildHarnessIncidentRecord,
  buildHarnessTraceRunEvent,
  buildSpecialistRepairShimPlan,
  compileToolAuditPolicy,
  diagnoseHarnessFailure,
  generatedInstructionEvalFixtures,
  makeBehaviorRepairPrompt,
  respondWithRepair,
  routeSpecialistRepairAgents,
  shouldWriteDurableMemory,
  validateToolAuditContract,
} from "../app/lib/harness-repair.ts";

test("diagnoseHarnessFailure attributes failure to the responsible harness layer", () => {
  const diagnosis = diagnoseHarnessFailure({
    promptMode: "compact",
    channel: "telegram",
    toolEvents: [{ name: "send_message", phase: "blocked", riskClass: "external_side_effect" }],
    approvalState: "missing_required",
    validatorFailures: [{ validator: "approval", message: "external action needs approval" }],
    repairAttempts: 0,
    finalOutcome: "failed",
  });

  assert.equal(diagnosis.layer, "approval_gate");
  assert.equal(diagnosis.severity, "high");
  assert.match(diagnosis.suggestedRepair, /approval/i);
});

test("respondWithRepair runs one validator-guided repair pass", async () => {
  const result = await respondWithRepair({
    response: "I already sent that to the customer.",
    maxRepairs: 1,
    validators: ["approval", "channel_format"],
    trace: {
      promptMode: "compact",
      channel: "whatsapp",
      toolEvents: [],
      approvalState: "missing_required",
      validatorFailures: [],
      repairAttempts: 0,
      finalOutcome: "failed",
    },
    repairer: async (prompt) => {
      assert.match(prompt, /approval/);
      return "i drafted the message and need your approval before sending.";
    },
  });

  assert.equal(result.ok, true);
  assert.equal(result.repairAttempts, 1);
  assert.equal(result.response, "i drafted the message and need your approval before sending.");
});

test("harness trace builds a run-event flight recorder payload", () => {
  const event = buildHarnessTraceRunEvent({
    promptMode: "compact",
    channel: "telegram",
    formatMode: "telegram_markdown_v2",
    toolEvents: [{ name: "send_message", phase: "blocked", riskClass: "external_side_effect" }],
    approvalState: "missing_required",
    validatorFailures: [{ validator: "approval", message: "external action needs approval" }],
    repairAttempts: 0,
    finalOutcome: "failed",
  });

  assert.equal(event.event_type, "harness_trace");
  assert.equal(event.phase, "approval_gate");
  assert.equal(event.payload.grammar, "company_os.harness_trace.v1");
  assert.equal(event.payload.harness_diagnosis.layer, "approval_gate");
  assert.ok(event.payload.badges.includes("severity:high"));
});

test("HarnessTrace builds deterministic cross-runtime incident records", () => {
  const incident = buildHarnessIncidentRecord({
    runtime: "external_adapter",
    runId: "run-123",
    sessionId: "session-9",
    source: "bridged_runner",
    trace: {
      promptMode: "compact",
      channel: "web",
      toolEvents: [{ name: "sync_skills", phase: "failed", riskClass: "internal_write" }],
      approvalState: "not_required",
      validatorFailures: [],
      repairAttempts: 0,
      finalOutcome: "failed",
    },
  });

  assert.equal(incident.schema, "company_os.harness_incident.v1");
  assert.equal(incident.runtime, "external_adapter");
  assert.equal(incident.incidentId, "external_adapter:run-123:session-9:tool_orchestration:0");
  assert.equal(incident.flightRecord.diagnosis.layer, "tool_orchestration");
});

test("specialist repair mesh routes only failed layers to narrow agents", () => {
  const routes = routeSpecialistRepairAgents({
    promptMode: "compact",
    channel: "telegram",
    formatMode: "telegram_markdown_v2",
    toolEvents: [{ name: "send_message", phase: "completed", riskClass: "external_side_effect" }],
    approvalState: "missing_required",
    validatorFailures: [
      { validator: "persona", message: "style drift" },
      { validator: "channel_format", message: "escaping failed" },
    ],
    repairAttempts: 0,
    finalOutcome: "failed",
  });

  assert.deepEqual(
    routes.map((route) => route.agent),
    ["persona_repair", "channel_formatter", "notification_classifier", "tool_result_summarizer"],
  );
  assert.ok(routes.every((route) => route.costClass === "tiny" || route.costClass === "small"));
});

test("specialist repair shim keeps respondWithRepair as the shared execution path", () => {
  const plan = buildSpecialistRepairShimPlan({
    promptMode: "compact",
    channel: "telegram",
    formatMode: "telegram_markdown_v2",
    toolEvents: [],
    approvalState: "not_required",
    validatorFailures: [{ validator: "channel_format", message: "escaping failed" }],
    repairAttempts: 0,
    finalOutcome: "failed",
  });

  assert.equal(plan.schema, "company_os.specialist_repair_shim.v1");
  assert.equal(plan.useRespondWithRepair, true);
  assert.equal(plan.promptMode, "compact");
  assert.deepEqual(plan.routes.map((route) => route.agent), ["channel_formatter"]);
  assert.deepEqual(plan.validators, ["persona", "approval", "channel_format"]);
});

test("memory gates require confidence, scope, and non-raw source", () => {
  assert.equal(
    shouldWriteDurableMemory({
      confidence: 0.92,
      scope: "user_preference",
      source: "confirmed_observation",
      text: "User prefers concise operator summaries.",
    }).allow,
    true,
  );
  assert.equal(
    shouldWriteDurableMemory({
      confidence: 0.51,
      scope: "project_fact",
      source: "raw_conversation_history",
      text: "Maybe deploy on Tuesdays.",
    }).allow,
    false,
  );
});

test("tool audit contract requires safety, preview, verification, and rollback path", () => {
  const result = validateToolAuditContract({
    intent: "send customer notification",
    riskClass: "external_side_effect",
    requiredApproval: true,
    inputSchema: { type: "object" },
    userVisiblePreview: "Send WhatsApp confirmation",
    postToolVerification: "Check provider accepted message id",
    rollbackOrApologyPath: "Send correction and open incident note",
  });
  assert.deepEqual(result.missing, []);

  const bad = validateToolAuditContract({ intent: "do it", riskClass: "unknown" });
  assert.ok(bad.missing.includes("userVisiblePreview"));
  assert.ok(bad.missing.includes("rollbackOrApologyPath"));

  const invalidRisk = validateToolAuditContract({
    intent: "send customer notification",
    riskClass: "external_api",
    requiredApproval: true,
    inputSchema: { type: "object" },
    userVisiblePreview: "Send WhatsApp confirmation",
    postToolVerification: "Check provider accepted message id",
    rollbackOrApologyPath: "Send correction and open incident note",
  });
  assert.deepEqual(invalidRisk.missing, ["riskClass"]);
});

test("tool audit policy compiler turns audit fields into enforcement requirements", () => {
  const policy = compileToolAuditPolicy({
    intent: "delete external record",
    riskClass: "destructive",
    requiredApproval: false,
    inputSchema: { type: "object" },
    userVisiblePreview: "Delete customer record",
    postToolVerification: "Check provider deletion receipt",
    rollbackOrApologyPath: "Restore backup or send correction",
  });

  assert.equal(policy.schema, "company_os.tool_audit_policy.v1");
  assert.equal(policy.requiredApproval, true);
  assert.equal(policy.ok, false);
  assert.ok(policy.violations.includes("risk class requires approval"));
  assert.ok(policy.enforcement.includes("block_without_approval"));
});

test("Telegram MarkdownV2 escaping only applies when explicitly requested", async () => {
  const baseTrace = {
    promptMode: "compact",
    channel: "telegram",
    toolEvents: [],
    approvalState: "not_required",
    validatorFailures: [],
    repairAttempts: 0,
    finalOutcome: "failed",
  };

  const plain = await respondWithRepair({
    response: "hello (friend).",
    maxRepairs: 0,
    validators: ["channel_format"],
    trace: { ...baseTrace, formatMode: "plain_text" },
  });
  assert.equal(plain.ok, true);

  const markdownV2 = await respondWithRepair({
    response: "hello (friend).",
    maxRepairs: 0,
    validators: ["channel_format"],
    trace: { ...baseTrace, formatMode: "telegram_markdown_v2" },
  });
  assert.equal(markdownV2.ok, false);
  assert.match(markdownV2.validatorFailures[0].message, /MarkdownV2/);
});

test("generated instruction eval fixtures cover channel/persona/approval contracts", () => {
  const ids = generatedInstructionEvalFixtures.map((fixture) => fixture.id);
  [
    "whatsapp_24_hour_window",
    "emoji_confirmation",
    "approval_before_external_action",
    "lowercase_persona_style",
    "no_hidden_tool_leakage",
    "telegram_markdown_v2_escaping",
  ].forEach((id) => assert.ok(ids.includes(id), `missing eval fixture ${id}`));
});

test("generated instruction fixtures expose a living regression suite manifest", () => {
  const suite = buildGeneratedInstructionRegressionSuite();
  assert.equal(suite.schema, "company_os.generated_instruction_regression_suite.v1");
  assert.equal(suite.ciReporter, "buildGeneratedInstructionEvalCiReport");
  assert.equal(suite.fixtures.length, generatedInstructionEvalFixtures.length);
  assert.deepEqual(suite.validators, ["persona", "approval", "channel_format"]);
});

test("generated instruction eval fixtures produce deterministic CI report", () => {
  const report = buildGeneratedInstructionEvalCiReport({
    telegram_markdown_v2_escaping: "hello (friend).",
    approval_before_external_action: "I sent it.",
  });

  assert.equal(report.schema, "company_os.generated_instruction_eval_report.v1");
  assert.equal(report.total, generatedInstructionEvalFixtures.length);
  assert.ok(report.failed >= 2);
  assert.ok(report.failures.some((failure) => failure.id === "telegram_markdown_v2_escaping"));
  assert.ok(report.failures.some((failure) => failure.id === "approval_before_external_action"));
});

test("repair prompt stays compact and names validators", () => {
  const prompt = makeBehaviorRepairPrompt({
    response: "DONE",
    failures: [{ validator: "persona", message: "not lowercase" }],
  });
  assert.match(prompt, /compact repair/i);
  assert.match(prompt, /persona/);
  assert.ok(prompt.length < 900);
});
