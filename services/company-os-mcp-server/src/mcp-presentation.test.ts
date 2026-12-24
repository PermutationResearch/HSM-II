import assert from "node:assert/strict";
import test from "node:test";
import { z } from "zod";

import { ApprovalRequiredError, CompanyOsMcpApiError } from "./client.js";
import {
  COMPANY_OS_RESULT_SCHEMA,
  createCompanyOsMcpErrorResult,
  createCompanyOsMcpSuccessResult,
} from "./mcp-presentation.js";
import { COMPANY_OS_RESULT_OUTPUT_SHAPE } from "./result-output-schema.js";

const context = {
  companyId: "company-1",
  consoleOrigin: "https://console.example.test",
  observedAt: "2026-09-03T12:00:00.000Z",
  toolAuthority: "read_only" as const,
};

test("result envelope preserves bounded task data and supplies a Console-ready presentation", () => {
  const data = {
    schema: "hsm.company_os.task_list.v1",
    tasks: [{ id: "task-1", title: "Prepare the brief" }],
    returned: 1,
    total: 1,
    limit: 50,
    evidence_refs: [{ kind: "task_event", id: "event-1", event_seq: 4 }],
  };
  const result = createCompanyOsMcpSuccessResult(
    "company_os_list_tasks",
    { company_id: "company-1" },
    data,
    context,
  );
  const envelope = result.structuredContent;

  assert.equal(envelope.schema, COMPANY_OS_RESULT_SCHEMA);
  assert.equal(envelope.kind, "task_list");
  assert.deepEqual(envelope.data, data);
  assert.deepEqual(envelope.subject, {
    company_id: "company-1",
    type: "task_list",
  });
  assert.equal(envelope.outcome.state, "succeeded");
  assert.equal(envelope.governance.disposition, "read_only");
  assert.equal(envelope.authority.payload_schema, "hsm.company_os.task_list.v1");
  assert.equal(envelope.authority.evidence_refs[0]?.id, "event-1");
  assert.equal(envelope.bounds.truncated, false);
  assert.equal(envelope.bounds.payload_bytes > 0, true);
  assert.equal(envelope.links[0]?.rel, "console");
  assert.match(
    envelope.links[0]?.href ?? "",
    /^https:\/\/console\.example\.test\/workspace\/issues/,
  );
  assert.match(result.content[0].text, /^# List Tasks/);
  assert.match(
    result.content[0].text,
    /Verification:\*\* Not Available|Verification: Not Available/,
  );
  assert.match(result.content[0].text, /tool success is not proof/);
});

test("verification remains explicit and is never inferred from a successful tool call", () => {
  const result = createCompanyOsMcpSuccessResult(
    "company_os_verify_run",
    { company_id: "company-1", run_id: "run-1" },
    {
      schema: "hsm.company_os.run_verification.v1",
      verified: false,
      has_drift: true,
      evidence_refs: [{ kind: "run_event", id: "event-2" }],
    },
    context,
  );

  assert.equal(result.structuredContent.outcome.state, "succeeded");
  assert.equal(result.structuredContent.authority.evidence_refs.length, 1);
  assert.match(result.content[0].text, /Verification:\*\* Not Verified|Verification: Not Verified/);
  assert.match(result.content[0].text, /not verified/);
});

test("approval, refusal, and infrastructure failure remain distinct result states", () => {
  const approval = createCompanyOsMcpErrorResult(
    "company_os_create_task",
    { company_id: "company-1" },
    new ApprovalRequiredError("creating a task"),
    context,
  );
  assert.equal(approval.isError, true);
  assert.equal(approval.structuredContent.outcome.state, "approval_required");
  assert.equal(approval.structuredContent.governance.disposition, "approval_required");
  assert.equal(approval.structuredContent.governance.approval?.required, true);

  const refusal = createCompanyOsMcpErrorResult(
    "company_os_execute_task",
    { company_id: "company-1", task_id: "task-1" },
    new CompanyOsMcpApiError(409, "execution refused", {
      error: "execution_intent_actor_claim_mismatch",
      receipt_id: "receipt-1",
    }),
    context,
  );
  assert.equal(refusal.structuredContent.outcome.state, "refused");
  assert.equal(
    refusal.structuredContent.governance.refusal?.reason_code,
    "execution_intent_actor_claim_mismatch",
  );
  assert.equal(refusal.structuredContent.governance.refusal?.receipt_ref, "receipt-1");

  const failure = createCompanyOsMcpErrorResult(
    "company_os_health",
    {},
    new Error("Company OS connection failed"),
    context,
  );
  assert.equal(failure.structuredContent.outcome.state, "failed");
  assert.equal(failure.structuredContent.governance.refusal, undefined);
});

test("oversized canonical data becomes an explicit partial result instead of malformed JSON", () => {
  const result = createCompanyOsMcpSuccessResult(
    "company_os_run_story",
    { company_id: "company-1", run_id: "run-1" },
    { schema: "hsm.company_os.run_story.v1", summary: "Large story", payload: "x".repeat(300_000) },
    context,
  );
  const envelope = result.structuredContent;

  assert.equal(envelope.outcome.state, "partial");
  assert.equal(envelope.outcome.code, "payload_omitted");
  assert.equal(envelope.data, null);
  assert.equal(envelope.bounds.truncated, true);
  assert.match(envelope.bounds.omissions[0] ?? "", /payload omitted/);
  assert.match(result.content[0].text, /Canonical payload omitted/);
});

test("presentation data redacts secret-shaped fields and does not invent Console links", () => {
  const result = createCompanyOsMcpSuccessResult(
    "company_os_get_company",
    {},
    {
      company: { id: "company-1", token: "super-secret", name: "Gestion Velora" },
      api_key: "fake-api-key-value",
    },
    { companyId: "company-1", observedAt: context.observedAt, toolAuthority: "read_only" },
  );

  const serialized = JSON.stringify(result.structuredContent);
  assert.equal(serialized.includes("super-secret"), false);
  assert.equal(serialized.includes("fake-api-key-value"), false);
  assert.equal(result.structuredContent.links.length, 0);
});

test("result projection sanitizes values that would violate the advertised envelope", () => {
  const result = createCompanyOsMcpSuccessResult(
    "company_os_list_tasks",
    {},
    {
      returned: -1,
      total: 1.5,
      limit: Number.NaN,
      evidence_refs: [{ kind: "k".repeat(120), id: "i".repeat(300), event_seq: -4 }],
    },
    {
      companyId: "company-1",
      consoleOrigin: "https://",
      observedAt: "not-a-date",
      toolAuthority: "read_only",
    },
  );

  assert.equal(result.structuredContent.links.length, 0);
  assert.equal(result.structuredContent.bounds.returned, null);
  assert.equal(result.structuredContent.bounds.total, null);
  assert.equal(result.structuredContent.bounds.limit, null);
  assert.equal(result.structuredContent.authority.evidence_refs[0]?.event_seq, undefined);
  assert.doesNotThrow(() =>
    z.object(COMPANY_OS_RESULT_OUTPUT_SHAPE).parse(result.structuredContent),
  );
});

test("verbose:false returns a compact result without the operator brief boilerplate", () => {
  const data = { schema: "hsm.company_os.task_list.v1", tasks: [] };
  const result = createCompanyOsMcpSuccessResult(
    "company_os_list_tasks",
    { company_id: "company-1" },
    data,
    context,
    { verbose: false },
  );
  const text = result.content[0].text;

  assert.equal(text.includes("# "), false);
  assert.equal(text.includes("Subject:"), false);
  assert.equal(text.includes("Authority:"), false);
  assert.equal(text.includes("Verification:"), false);
  assert.equal(text.includes("Evidence:"), false);
  assert.equal(text.includes("Next:"), false);
  assert.match(text, /^Succeeded/);
  assert.match(text, /```json/);
  assert.equal(result.structuredContent.schema, COMPANY_OS_RESULT_SCHEMA);
  assert.deepEqual(result.structuredContent.data, data);
});

test("verbose defaults to the full operator brief", () => {
  const result = createCompanyOsMcpSuccessResult(
    "company_os_list_tasks",
    { company_id: "company-1" },
    { schema: "hsm.company_os.task_list.v1", tasks: [] },
    context,
  );
  assert.match(result.content[0].text, /^# List Tasks/);
  assert.match(result.content[0].text, /Subject:/);
});

test("the text spends its limit on data, not on indentation", () => {
  const text = (rows: number) => {
    const tasks = Array.from({ length: rows }, (_, id) => ({
      id,
      state: "open",
      tags: ["a", "b"],
    }));
    const shown = createCompanyOsMcpSuccessResult("company_os_list_tasks", {}, { tasks }, context)
      .content[0].text;
    return { tasks, body: shown.split("```json\n")[1].split("\n```")[0] };
  };
  const few = text(2);
  assert.equal(few.body, JSON.stringify({ tasks: few.tasks }, null, 2));
  const many = text(150);
  assert.deepEqual(
    JSON.parse(many.body),
    { tasks: many.tasks },
    "all of it, since it fits when compact",
  );
  const tooMany = text(900);
  assert.ok(tooMany.body.startsWith(JSON.stringify({ tasks: tooMany.tasks }).slice(0, 8_000)));
  assert.match(tooMany.body, /canonical data truncated/);
});
