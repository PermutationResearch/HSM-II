import assert from "node:assert/strict";
import test from "node:test";

import { createAgentChatTurnRunner } from "../app/lib/agent-chat-turn-runtime.ts";

const request = {
  taskId: "task-1",
  persona: "operator",
  companyId: "company-1",
  notes: [],
};

test("turn runner emits only the first terminal event", async () => {
  const observed = [];
  const run = createAgentChatTurnRunner(async (_request, write) => {
    await write({ type: "done", ok: true, outcome: "final_answer", reply: "Ready." });
    await write({ type: "done", ok: true, outcome: "final_answer", reply: "Duplicate." });
    await write({ type: "error", message: "Late failure" });
  });

  const result = await run(request, async (event) => observed.push(event));

  assert.deepEqual(observed.map((event) => event.type), ["done"]);
  assert.equal(result.state, "done");
  assert.equal(result.event.reply, "Ready.");
});

test("turn runner does not replace an error with a late success", async () => {
  const observed = [];
  const run = createAgentChatTurnRunner(async (_request, write) => {
    await write({ type: "error", code: "upstream_failed", message: "Upstream failed" });
    await write({ type: "done", ok: true, reply: "Late success" });
  });

  const result = await run(request, async (event) => observed.push(event));

  assert.deepEqual(observed.map((event) => event.type), ["error"]);
  assert.equal(result.state, "error");
  assert.equal(result.event.message, "Upstream failed");
});

test("turn runner absorbs an implementation throw after a terminal event", async () => {
  const observed = [];
  const run = createAgentChatTurnRunner(async (_request, write) => {
    await write({ type: "done", ok: true, reply: "Committed." });
    throw new Error("late cleanup failure");
  });

  const result = await run(request, async (event) => observed.push(event));

  assert.deepEqual(observed.map((event) => event.type), ["done"]);
  assert.equal(result.state, "done");
  assert.equal(result.event.reply, "Committed.");
});
