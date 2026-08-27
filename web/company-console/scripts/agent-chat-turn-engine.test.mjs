import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

import {
  agentChatTurnJsonResult,
  createAgentChatTurnRunner,
} from "../app/lib/agent-chat-turn-runtime.ts";

const request = {
  taskId: "task-1",
  persona: "operator",
  companyId: "company-1",
  notes: [{ at: "2026-08-26T00:00:00Z", actor: "operator", text: "status" }],
};

const ROOT = resolve(import.meta.dirname, "..");

test("shared turn runner preserves ordered events and returns the typed done result", async () => {
  const observed = [];
  const run = createAgentChatTurnRunner(async (_request, write) => {
    await write({ type: "phase", phase: "routed" });
    await write({
      type: "done",
      ok: true,
      outcome: "final_answer",
      reply: "Ready.",
      at: "2026-08-26T00:00:01Z",
    });
  });

  const result = await run(request, async (event) => observed.push(event));

  assert.deepEqual(observed.map((event) => event.type), ["phase", "done"]);
  assert.equal(result.state, "done");
  assert.equal(result.event.reply, "Ready.");
  assert.deepEqual(agentChatTurnJsonResult(result), {
    body: {
      ok: true,
      outcome: "final_answer",
      reply: "Ready.",
      at: "2026-08-26T00:00:01Z",
    },
    status: 200,
  });
});

test("shared turn runner preserves typed error status for the JSON adapter", async () => {
  const run = createAgentChatTurnRunner(async (_request, write) => {
    await write({
      type: "error",
      code: "worker_evidence_missing",
      message: "Verified evidence is required.",
      http_status: 409,
    });
  });

  const result = await run(request, async () => {});

  assert.equal(result.state, "error");
  assert.deepEqual(agentChatTurnJsonResult(result), {
    body: {
      ok: false,
      error: "Verified evidence is required.",
      code: "worker_evidence_missing",
      http_status: 409,
    },
    status: 409,
  });
});

test("stream adapter treats error and done events as terminal", () => {
  const source = readFileSync(
    resolve(ROOT, "app/api/agent-chat-reply/stream/route.ts"),
    "utf8",
  );

  assert.match(
    source,
    /obj\.type === "done" \|\| obj\.type === "error"/,
    "an error event must prevent a second synthetic done terminal",
  );
});

test("shared turn runner normalizes unknown events without inventing success", async () => {
  const observed = [];
  const run = createAgentChatTurnRunner(async (_request, write) => {
    await write({ type: "future_internal_event", value: 1 });
  });

  const result = await run(request, async (event) => observed.push(event));

  assert.deepEqual(observed.map((event) => event.type), ["runtime_raw"]);
  assert.deepEqual(result, { state: "incomplete" });
  assert.equal(agentChatTurnJsonResult(result).status, 502);
});
