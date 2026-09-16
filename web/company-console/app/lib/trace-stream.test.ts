import assert from "node:assert/strict";
import { describe, it } from "node:test";

import type { JsonObject } from "./json-value";
import { liveTraceRows, parseTraceStreamEvent, reduceTraceStreamEvent } from "./trace-stream";

const companyId = "22222222-2222-4222-8222-222222222222";
const runId = "11111111-1111-4111-8111-111111111111";

function event(kind: string, extra: JsonObject = {}) {
  return parseTraceStreamEvent({
    schema: "hsm.company_os.trace_stream_event.v1",
    company_id: companyId,
    sequence: 1,
    observed_at: "2026-09-15T12:00:01Z",
    kind,
    run_id: runId,
    trace_id: runId.replaceAll("-", ""),
    ...extra,
  }, companyId);
}

describe("live trace stream", () => {
  it("renders a span while its run is still running", () => {
    let state = reduceTraceStreamEvent(new Map(), event("run_started", {
      status: "running",
      started_at: "2026-09-15T12:00:00Z",
      operation: "invoke_agent",
      agent_name: "Operator",
    }));
    state = reduceTraceStreamEvent(state, event("span_started", {
      span_id: "aaaaaaaaaaaaaaaa",
      parent_span_id: "bbbbbbbbbbbbbbbb",
      status: "running",
      started_at: "2026-09-15T12:00:01Z",
      operation: "execute_tool",
      tool_name: "inspect",
    }));
    const rows = liveTraceRows(state);
    assert.equal(rows.length, 1);
    assert.equal(rows[0]["attributes.hsm.run_status"], "running");
    assert.equal(rows[0]["attributes.hsm.child_span_count"], 1);
  });

  it("rejects an event for another company", () => {
    assert.throws(() => parseTraceStreamEvent({
      schema: "hsm.company_os.trace_stream_event.v1",
      company_id: "33333333-3333-4333-8333-333333333333",
      sequence: 1,
      observed_at: "2026-09-15T12:00:01Z",
      kind: "heartbeat",
    }, companyId), /company boundary/);
  });

  it("reset deterministically clears the live overlay", () => {
    const running = reduceTraceStreamEvent(new Map(), event("run_started", { status: "running" }));
    assert.equal(reduceTraceStreamEvent(running, event("reset")).size, 0);
  });
});
