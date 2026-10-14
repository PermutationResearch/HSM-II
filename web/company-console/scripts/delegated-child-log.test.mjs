import assert from "node:assert/strict";
import test from "node:test";

import {
  childLogPageUrl,
  childLogReferenceMatchesCompany,
  fetchDelegatedChildLogPage,
  parseDelegatedChildReceipt,
  parseDelegatedChildReceiptFromToolEvent,
  safeChildEventPayload,
} from "../app/lib/delegated-child-log.ts";

const companyId = "11111111-1111-4111-8111-111111111111";
const runId = "22222222-2222-4222-8222-222222222222";
const otherCompanyId = "33333333-3333-4333-8333-333333333333";

function receipt(overrides = {}) {
  return {
    schema: "hsm.company_os.delegated_child_receipt.v1",
    status: "success",
    role: "researcher",
    workflow_role: "source review",
    summary: "Compared the current sources and recorded the findings.",
    log_reference: {
      schema: "hsm.company_os.run_log_reference.v1",
      company_id: companyId,
      run_id: runId,
      source: "run_execution_events",
      after_seq: 0,
      through_seq: 4,
    },
    ...overrides,
  };
}

function event(eventSeq, overrides = {}) {
  return {
    run_id: runId,
    event_seq: eventSeq,
    event_type: "tool_complete",
    ts: "2026-10-05T15:00:00Z",
    phase: "execution",
    tool_name: "company_search",
    payload: { query: "source review" },
    ...overrides,
  };
}

function page(events) {
  return new Response(JSON.stringify({ run_id: runId, events, high_water_seq: 4 }), {
    status: 200,
    headers: { "content-type": "application/json" },
  });
}

test("extracts delegated receipts from MCP wrappers and JSON tool text", () => {
  const expected = {
    role: "researcher",
    workflowRole: "source review",
    summary: "Compared the current sources and recorded the findings.",
    reference: { companyId, runId, afterSeq: 0, throughSeq: 4 },
  };
  assert.deepEqual(
    parseDelegatedChildReceipt({ structuredContent: { receipt: receipt() } }),
    expected,
  );
  assert.deepEqual(
    parseDelegatedChildReceipt({ structured_content: { content: [{ type: "text", text: JSON.stringify(receipt()) }] } }),
    expected,
  );
  assert.deepEqual(parseDelegatedChildReceipt({ result: receipt() }), expected);
  for (const alias of ["structured_data", "structuredContent", "structured_content", "data", "result", "output"]) {
    assert.deepEqual(parseDelegatedChildReceiptFromToolEvent({ [alias]: receipt() }), expected);
  }
  assert.deepEqual(parseDelegatedChildReceiptFromToolEvent({ message: JSON.stringify(receipt()) }), expected);
  assert.deepEqual(
    parseDelegatedChildReceipt(`Completed child run:\n${JSON.stringify(receipt())}`),
    expected,
  );
  const longReceipt = parseDelegatedChildReceipt(receipt({ summary: "x".repeat(2_000) }));
  assert.ok(longReceipt);
  assert.match(longReceipt.summary, /truncated/);
});

test("rejects unsupported schemas, malformed IDs, and invalid sequence ranges", () => {
  assert.equal(parseDelegatedChildReceipt(receipt({ schema: "unknown" })), null);
  assert.equal(parseDelegatedChildReceipt(receipt({
    log_reference: { ...receipt().log_reference, company_id: "company/other" },
  })), null);
  assert.equal(parseDelegatedChildReceipt(receipt({
    log_reference: { ...receipt().log_reference, through_seq: -1 },
  })), null);
  assert.equal(parseDelegatedChildReceipt(receipt({
    log_reference: { ...receipt().log_reference, after_seq: 5, through_seq: 4 },
  })), null);
});

test("company scope is checked before a same-origin fetch and ranges cannot expand", async () => {
  const parsed = parseDelegatedChildReceipt(receipt());
  assert.ok(parsed);
  assert.equal(childLogReferenceMatchesCompany(parsed.reference, otherCompanyId), false);
  assert.throws(
    () => childLogPageUrl(parsed.reference, 5),
    /Invalid child log page request/,
  );
  let calls = 0;
  await assert.rejects(
    fetchDelegatedChildLogPage(parsed.reference, otherCompanyId, 0, {
      fetcher: async () => {
        calls += 1;
        return page([]);
      },
    }),
    /does not match the selected company/,
  );
  assert.equal(calls, 0);
});

test("pages with an exclusive cursor while holding the captured through_seq fixed", async () => {
  const parsed = parseDelegatedChildReceipt(receipt());
  assert.ok(parsed);
  const requests = [];
  const fetcher = async (url, init) => {
    requests.push({ url, init });
    return requests.length === 1 ? page([event(1), event(2)]) : page([event(3), event(4)]);
  };

  const first = await fetchDelegatedChildLogPage(parsed.reference, companyId, 0, {
    fetcher,
    limit: 2,
  });
  assert.deepEqual(first.events.map((row) => row.eventSeq), [1, 2]);
  assert.equal(first.nextAfterSeq, 2);

  const second = await fetchDelegatedChildLogPage(parsed.reference, companyId, first.nextAfterSeq, {
    fetcher,
    limit: 2,
  });
  assert.deepEqual(second.events.map((row) => row.eventSeq), [3, 4]);
  assert.equal(second.nextAfterSeq, null);
  assert.equal(requests[0].url, "/api/company/companies/11111111-1111-4111-8111-111111111111/agent-runs/22222222-2222-4222-8222-222222222222/execution-events?after_seq=0&through_seq=4&limit=2");
  assert.equal(requests[1].url, "/api/company/companies/11111111-1111-4111-8111-111111111111/agent-runs/22222222-2222-4222-8222-222222222222/execution-events?after_seq=2&through_seq=4&limit=2");
  assert.equal(requests[0].init.credentials, "same-origin");
  assert.equal(requests[1].init.cache, "no-store");
});

test("keeps only events for the referenced run and sequence interval", async () => {
  const parsed = parseDelegatedChildReceipt(receipt());
  assert.ok(parsed);
  const result = await fetchDelegatedChildLogPage(parsed.reference, companyId, 1, {
    limit: 10,
    fetcher: async () => page([
      event(1),
      event(2),
      event(5),
      event(3, { run_id: otherCompanyId }),
    ]),
  });
  assert.deepEqual(result.events.map((row) => row.eventSeq), [2]);
});

test("redacts credential-like payload fields and bounds the expanded view", () => {
  assert.equal(
    safeChildEventPayload({ api_key: "secret", nested: { authorization: "Bearer token", status: "ok" } }),
    '{\n  "api_key": "[redacted]",\n  "nested": {\n    "authorization": "[redacted]",\n    "status": "ok"\n  }\n}',
  );
  assert.match(safeChildEventPayload("x".repeat(30_000)), /truncated/);
  const oversized = Object.fromEntries(Array.from({ length: 24 }, (_, index) => [`field_${index}`, "x".repeat(1_000)]));
  assert.match(safeChildEventPayload(oversized), /payload truncated/);
});
