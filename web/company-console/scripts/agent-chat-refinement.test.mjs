import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

import {
  AGENT_CHAT_REFINEMENT_SYSTEM_PROMPT,
  MAX_REFINEMENT_INPUT_CHARS,
  normalizeRefinementOutput,
  parseRefinementRequest,
  parseRefinementTrigger,
} from "../app/lib/agent-chat-refinement.mjs";

test("detects slash and whole-token marker triggers without lookalikes", () => {
  assert.deepEqual(parseRefinementTrigger("/refine make cards stop jumping"), {
    text: "make cards stop jumping",
    trigger: "slash",
  });
  assert.deepEqual(parseRefinementTrigger("make cards stop jumping -refine"), {
    text: "make cards stop jumping",
    trigger: "marker",
  });
  assert.equal(parseRefinementTrigger("pre-refine this later"), null);
});

test("bounds and normalizes preview-only refinement requests", () => {
  assert.deepEqual(parseRefinementRequest(null), { ok: false, error: "JSON object required" });
  assert.equal(parseRefinementRequest({ companyId: "c", message: "" }).ok, false);
  assert.equal(
    parseRefinementRequest({ companyId: "c", message: "x".repeat(MAX_REFINEMENT_INPUT_CHARS + 1) }).ok,
    false,
  );
  assert.deepEqual(parseRefinementRequest({ companyId: " c ", message: " draft " }), {
    ok: true,
    value: { companyId: "c", message: "draft", persona: "", taskTitle: "" },
  });
});

test("rejects empty model output and encodes the no-invention contract", () => {
  assert.throws(() => normalizeRefinementOutput("  "), /empty text/);
  assert.equal(normalizeRefinementOutput("  precise prompt  "), "precise prompt");
  assert.match(AGENT_CHAT_REFINEMENT_SYSTEM_PROMPT, /never invention/i);
  assert.match(AGENT_CHAT_REFINEMENT_SYSTEM_PROMPT, /Preserve every concrete detail/i);
  assert.match(AGENT_CHAT_REFINEMENT_SYSTEM_PROMPT, /Do not answer the request/i);
});

test("route is authenticated and contains no task, note, or worker dispatch seam", () => {
  const route = readFileSync(new URL("../app/api/agent-chat-refine/route.ts", import.meta.url), "utf8");
  assert.match(route, /verifyOperatorToken/);
  assert.match(route, /rateLimitFromRequest/);
  assert.match(route, /sent:\s*false/);
  assert.doesNotMatch(route, /createCompanyTask|postTaskStigmergicNote|dispatchSkillToWorker|execute-worker/);
});

test("server bounds the provider response before parsing it", () => {
  const server = readFileSync(
    new URL("../app/lib/agent-chat-refinement-server.ts", import.meta.url),
    "utf8",
  );
  assert.match(server, /readJsonCapped\(response, MAX_PROVIDER_RESPONSE_BYTES\)/);
  assert.doesNotMatch(server, /await response\.text\(\)/);
});

test("composer intercepts refinement commands before its first task mutation", () => {
  const controller = readFileSync(
    new URL("../app/lib/use-agent-chat-session-controller.ts", import.meta.url),
    "utf8",
  );
  const rail = readFileSync(
    new URL("../app/components/console/WorkspaceRightRail.tsx", import.meta.url),
    "utf8",
  );
  const composer = readFileSync(
    new URL("../app/components/console/WorkspaceAgentChatComposer.tsx", import.meta.url),
    "utf8",
  );
  const sendStart = controller.indexOf("async function executeHandoff");
  const trigger = controller.indexOf("if (parseRefinementTrigger", sendStart);
  const firstMutation = controller.indexOf("await persistOperatorTurn", sendStart);
  assert.ok(sendStart >= 0 && trigger > sendStart && firstMutation > trigger);
  assert.match(rail, /WorkspaceAgentChatComposer/);
  assert.match(composer, /AgentChatRefinementPreview/);
  assert.match(rail, /\/api\/agent-chat-refine/);
});
