import assert from "node:assert/strict";
import test from "node:test";

import { projectWorkTrace } from "../app/lib/live-work-trace.ts";

test("projects tool lifecycle into a single sanitized activity row", () => {
  const events = [
    { type: "phase", phase: "stream_open", secret: "do-not-show" },
    {
      type: "runtime",
      payload: {
        event_type: "tool_start",
        tool_name: "web_search",
        call_id: "call-1",
        input: { query: "private operator prompt" },
      },
    },
    {
      type: "runtime",
      payload: {
        event_type: "tool_complete",
        tool_name: "web_search",
        call_id: "call-1",
        success: true,
      },
    },
  ];

  const trace = projectWorkTrace(events, { running: true });
  assert.equal(trace.find((item) => item.id === "tool:call-1")?.state, "complete");
  assert.equal(trace.find((item) => item.id === "tool:call-1")?.label, "Checked supporting sources");
  assert.doesNotMatch(JSON.stringify(trace), /private operator prompt|do-not-show/);
  assert.equal(trace.at(-1)?.state, "active");
});

test("shows approval and verified completion without exposing runtime messages", () => {
  const trace = projectWorkTrace(
    [
      {
        type: "runtime",
        payload: {
          event_type: "waiting_approval",
          call_id: "approval-1",
          message: "raw internal approval payload with token=secret",
        },
      },
      { type: "done", ok: true, execution_verified: true, reply: "private final answer" },
    ],
    { running: false },
  );

  assert.equal(trace[0]?.label, "Waiting for your authorization");
  assert.equal(trace[1]?.label, "Completed with verified evidence");
  assert.equal(trace[1]?.verified, true);
  assert.doesNotMatch(JSON.stringify(trace), /token=secret|private final answer/);
});

test("reports client failure as a safe terminal event", () => {
  const trace = projectWorkTrace([], { running: false, error: "sensitive stack trace" });
  assert.deepEqual(trace, [{ id: "client-error", label: "Work stopped safely", state: "failed" }]);
});

