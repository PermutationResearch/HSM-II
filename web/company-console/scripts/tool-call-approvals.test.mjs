import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { loadPendingToolApprovals, decideToolApproval } from "../app/lib/tool-call-approvals.ts";
import { ToolProposal } from "../app/workspace/approvals/ToolApprovalInbox.tsx";

const companyId = "a8504748-1a89-4ef3-8ec4-06784d44d236";
const path = `/api/company/companies/${companyId}/tool-call-approvals`;
const approval = {
  approval_request_id: "acc96db0-52aa-44d1-9300-3df56a112e96",
  approval_key: `approval:v1:${"1".repeat(64)}`,
  tool_key: "maintenance.dispatch",
  input_digest: `sha256:${"2".repeat(64)}`,
  args: { unit: "Room B", access_code: "[redacted]" },
  summary: "Repair a leaking tap",
  untrusted_input: true,
  task_id: "806caf1c-3a6a-4180-81a5-77fa34db7262",
  run_id: "fc6df732-cce5-4751-a4fa-7a4e5dfcba60",
  expires_at: "2999-04-02T14:00:00Z",
};
const receipt = {
  approval_key: approval.approval_key,
  approval_request_id: approval.approval_request_id,
  receipt_event_id: "fe9a6256-e7ce-4f7a-8a08-c2daa295fb12",
  status: "approved",
  one_shot: true,
};

test("the reviewer sees the pending tool, redacted arguments, taint and linked evidence", async (t) => {
  t.mock.method(globalThis, "fetch", async (url, init) => {
    assert.equal(url, path + "/pending");
    assert.equal(init.credentials, "same-origin");
    return Response.json({ company_id: companyId, requests: [approval] });
  });
  const [request] = await loadPendingToolApprovals(companyId);
  const markup = renderToStaticMarkup(
    React.createElement(ToolProposal, { request, busy: false, onDecide() {} }),
  );
  for (const value of [
    approval.tool_key,
    approval.input_digest,
    approval.task_id,
    approval.run_id,
    approval.expires_at,
    "Room B",
    "[redacted]",
  ]) {
    assert.ok(markup.includes(value), `missing ${value}`);
  }
  assert.match(markup, /untrusted/i);
  assert.match(markup, /Approve once/);
  assert.match(markup, /Reject/);
});

test("expired requests cannot be approved or rejected", () => {
  const markup = renderToStaticMarkup(
    React.createElement(ToolProposal, {
      request: { ...approval, expires_at: "2000-01-01T00:00:00Z" },
      busy: false,
      onDecide() {},
    }),
  );
  assert.match(markup, /expired/i);
  assert.doesNotMatch(markup, /Approve once|Reject/);
});

test("a proposal expiring during review cannot be submitted", async (t) => {
  const post = t.mock.method(globalThis, "fetch", async () => Response.json(receipt));
  await assert.rejects(
    decideToolApproval(companyId, { ...approval, expires_at: "2000-01-01T00:00:00Z" }, "approve"),
    /expired/i,
  );
  assert.equal(post.mock.callCount(), 0);
});

test("pending proposals cannot cross the selected company boundary", async (t) => {
  t.mock.method(globalThis, "fetch", async () =>
    Response.json({ company_id: "other", requests: [approval] }),
  );
  await assert.rejects(loadPendingToolApprovals(companyId), /company/i);
});

test("access denied prompts the reviewer to use an authorized session", async (t) => {
  t.mock.method(globalThis, "fetch", async () => Response.json({}, { status: 403 }));
  await assert.rejects(loadPendingToolApprovals(companyId), /owner or admin/i);
  await assert.rejects(decideToolApproval(companyId, approval, "reject"), /owner or admin/i);
});

test("incomplete approval data cannot offer an actionable review", async (t) => {
  t.mock.method(globalThis, "fetch", async () =>
    Response.json({ company_id: companyId, requests: [{ ...approval, input_digest: null }] }),
  );
  await assert.rejects(loadPendingToolApprovals(companyId), /incomplete/i);
});

for (const [decision, status] of [
  ["approve", "approved"],
  ["reject", "rejected"],
]) {
  test(`${decision} sends only the exact server identities and decision and requires a receipt`, async (t) => {
    const fetchCall = t.mock.method(globalThis, "fetch", async (url, init) => {
      assert.equal(url, path + "/decision");
      assert.equal(init.method, "POST");
      assert.equal(init.credentials, "same-origin");
      assert.deepEqual(JSON.parse(init.body), {
        approval_request_id: approval.approval_request_id,
        approval_key: approval.approval_key,
        decision,
      });
      return Response.json({ ...receipt, status });
    });
    const result = await decideToolApproval(companyId, approval, decision);
    assert.equal(result.receiptId, receipt.receipt_event_id);
    assert.equal(result.status, status);
    assert.equal(fetchCall.mock.callCount(), 1, "the browser must not retry or execute the tool");
  });
}

test("stale requests report a conflict without retrying the decision", async (t) => {
  const post = t.mock.method(globalThis, "fetch", async () => Response.json({}, { status: 409 }));
  await assert.rejects(decideToolApproval(companyId, approval, "approve"), /no longer pending/i);
  assert.equal(post.mock.callCount(), 1);
});

test("a different request's receipt cannot confirm approval", async (t) => {
  t.mock.method(globalThis, "fetch", async () =>
    Response.json({ ...receipt, approval_request_id: "other" }),
  );
  await assert.rejects(decideToolApproval(companyId, approval, "approve"), /receipt/i);
});
