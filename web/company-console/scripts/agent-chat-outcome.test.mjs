import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { resolve } from "node:path";

const outcomeSource = readFileSync(resolve(import.meta.dirname, "../app/lib/agent-chat-outcome.ts"), "utf8");
const outcomeModule = await import(
  `data:text/javascript;base64,${Buffer.from(stripTypeScriptTypes(outcomeSource)).toString("base64")}`
);
const { classifyAgentChatOutcome } = outcomeModule;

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
