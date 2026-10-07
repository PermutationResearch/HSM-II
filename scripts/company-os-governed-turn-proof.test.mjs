import assert from "node:assert/strict";
import test from "node:test";
import {
  evaluateGovernedTurn,
  governanceReceiptId,
  receiptIdsToFetch,
} from "./company-os-governed-turn-proof.mjs";

const runId = "1b4e28ba-2fa1-41d2-883f-0016d3cca427";
const finishEventId = "6f1c2a77-3b4d-4e8f-9a10-b2c3d4e5f601";
const finishReceiptId = "fe91b438-8a7c-4c60-8736-e851978fd47c";
const actionId = "0d6f3c2e-8b1a-4c5d-9e7f-a1b2c3d4e5f6";
const authReceiptId = "3a2b1c0d-4e5f-4a6b-8c7d-9e0f1a2b3c4d";
const settleReceiptId = "7c8d9e0f-1a2b-4c3d-8e4f-5a6b7c8d9e0f";
const model = "openai-codex/gpt-5.6-sol";

function binding() {
  return { provider: "omp", model, requested_model: model, effective_model: model, source: "terminal_selected" };
}

function events({ tool = "completed" } = {}) {
  const list = [
    { id: "a0000000-0000-4000-8000-000000000001", event_type: "terminal_model_started", backend: "omp", model, payload: {} },
    { id: "a0000000-0000-4000-8000-000000000002", event_type: "terminal_model_completed", backend: "omp", model, payload: {} },
  ];
  if (tool) {
    list.push({
      id: "a0000000-0000-4000-8000-000000000003",
      event_type: `terminal_tool_${tool}`,
      phase: tool,
      backend: "omp",
      model,
      tool_name: "read",
      payload: {
        action_id: actionId,
        authorization_receipt_id: authReceiptId,
        settlement_receipt_id: tool === "denied" ? null : settleReceiptId,
      },
    });
  }
  list.push({
    id: finishEventId,
    event_type: "terminal_run_finished",
    phase: "success",
    backend: "omp",
    model,
    payload: {
      receipt: {
        provider: "omp", requested_model: model, effective_model: model,
        model_source: "terminal_selected", fallback_reason: null, host_model_binding: binding(),
      },
    },
  });
  return list;
}

function receipts({ denied = false } = {}) {
  return {
    [governanceReceiptId(finishReceiptId)]: {
      kind: "terminal_run_finished", subject_id: runId,
      payload: { status: "success", execution_event_id: finishEventId },
    },
    [governanceReceiptId(authReceiptId)]: {
      kind: denied ? "run_capability_action_denied" : "run_capability_action_allowed",
      subject_id: actionId, payload: { run_id: runId },
    },
    [governanceReceiptId(settleReceiptId)]: {
      kind: "run_capability_action_settled", subject_id: actionId, payload: { run_id: runId },
    },
  };
}

const failed = (verdict) => verdict.checks.filter((item) => !item.ok).map((item) => item.name);

test("a settled tool call and settled finish receipt pass every check", () => {
  const verdict = evaluateGovernedTurn({
    runId, events: events(), receipts: receipts(), finishReceiptId, expectedModel: model, chatExitCode: 0,
  });
  assert.deepEqual(failed(verdict), [], JSON.stringify(verdict.checks, null, 2));
  assert.equal(verdict.pass, true);
});

test("an explicit host denial counts as the governed tool outcome", () => {
  const verdict = evaluateGovernedTurn({
    runId, events: events({ tool: "denied" }), receipts: receipts({ denied: true }), finishReceiptId,
  });
  assert.equal(verdict.pass, true, JSON.stringify(verdict.checks, null, 2));
});

test("a turn without a governed tool call fails, however clean its finish", () => {
  const verdict = evaluateGovernedTurn({ runId, events: events({ tool: null }), receipts: receipts(), finishReceiptId });
  assert.deepEqual(failed(verdict), ["governed_tool", "tool_receipts"]);
});

test("a failed tool call is not a host effect", () => {
  const verdict = evaluateGovernedTurn({ runId, events: events({ tool: "failed" }), receipts: receipts(), finishReceiptId });
  assert.deepEqual(failed(verdict), ["governed_tool", "tool_receipts"]);
});

test("a nonzero chat exit fails even when the host settled the run", () => {
  const verdict = evaluateGovernedTurn({ runId, events: events(), receipts: receipts(), finishReceiptId, chatExitCode: 1 });
  assert.deepEqual(failed(verdict), ["chat_exit"]);
});

test("an error outcome fails the finish checks", () => {
  const list = events();
  list.at(-1).phase = "error";
  const bodies = receipts();
  bodies[governanceReceiptId(finishReceiptId)].payload.status = "error";
  const verdict = evaluateGovernedTurn({ runId, events: list, receipts: bodies, finishReceiptId });
  assert.deepEqual(failed(verdict), ["run_finished", "finish_receipt"]);
});

test("a model fallback or a model other than the requested one fails the model check", () => {
  const fallback = events();
  fallback.at(-1).payload.receipt.effective_model = "other/model";
  fallback.at(-1).payload.receipt.fallback_reason = "provider_unavailable";
  assert.deepEqual(failed(evaluateGovernedTurn({ runId, events: fallback, receipts: receipts(), finishReceiptId })), ["model"]);

  const verdict = evaluateGovernedTurn({
    runId, events: events(), receipts: receipts(), finishReceiptId, expectedModel: "other/model",
  });
  assert.deepEqual(failed(verdict), ["model"]);
});

test("a harness other than omp fails the harness check", () => {
  const list = events();
  list.at(-1).backend = "codex";
  assert.deepEqual(failed(evaluateGovernedTurn({ runId, events: list, receipts: receipts(), finishReceiptId })), ["harness"]);
});

test("receipts missing on the host or linked to another run fail", () => {
  const missingFinish = receipts();
  delete missingFinish[governanceReceiptId(finishReceiptId)];
  assert.deepEqual(
    failed(evaluateGovernedTurn({ runId, events: events(), receipts: missingFinish, finishReceiptId })),
    ["finish_receipt"],
  );

  const otherRun = receipts();
  otherRun[governanceReceiptId(settleReceiptId)].payload.run_id = "99999999-9999-4999-8999-999999999999";
  assert.deepEqual(
    failed(evaluateGovernedTurn({ runId, events: events(), receipts: otherRun, finishReceiptId })),
    ["tool_receipts"],
  );

  assert.deepEqual(
    failed(evaluateGovernedTurn({ runId, events: events(), receipts: receipts(), finishReceiptId: undefined })),
    ["finish_receipt"],
  );
});

test("receiptIdsToFetch names the finish receipt and the first governed tool's receipts", () => {
  assert.deepEqual(receiptIdsToFetch(events(), finishReceiptId), [
    governanceReceiptId(finishReceiptId),
    governanceReceiptId(authReceiptId),
    governanceReceiptId(settleReceiptId),
  ]);
  assert.deepEqual(receiptIdsToFetch(events({ tool: "denied" }), finishReceiptId), [
    governanceReceiptId(finishReceiptId),
    governanceReceiptId(authReceiptId),
  ]);
});
