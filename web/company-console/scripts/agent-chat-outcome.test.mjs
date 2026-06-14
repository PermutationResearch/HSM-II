import test from "node:test";
import assert from "node:assert/strict";

import { classifyAgentChatOutcome } from "../app/lib/agent-chat-outcome.ts";

test("classifyAgentChatOutcome keeps worker handoff distinct from verified completion", () => {
  assert.equal(
    classifyAgentChatOutcome({
      ok: true,
      status: "running",
      executionVerified: false,
      finalized: false,
    }),
    "worker_handoff_pending",
  );
  assert.equal(
    classifyAgentChatOutcome({
      ok: true,
      status: "success",
      executionVerified: true,
      finalized: true,
    }),
    "verified_worker_completion",
  );
});

test("classifyAgentChatOutcome rejects unverified terminal worker results", () => {
  assert.equal(
    classifyAgentChatOutcome({
      ok: true,
      status: "success",
      executionVerified: false,
      finalized: true,
    }),
    "worker_rejected_unverified",
  );
  assert.equal(classifyAgentChatOutcome({ ok: false }), "worker_rejected_unverified");
});
