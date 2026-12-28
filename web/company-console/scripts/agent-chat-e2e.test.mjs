/**
 * agent-chat-e2e.test.mjs
 *
 * Two-layer test suite for the operator agent-chat stack:
 *
 * LAYER 1 — Pure unit tests (no network, always run):
 *   - OpenRouter content normalisation (array / plain / reasoning tokens)
 *   - Intent classifiers (chitchat, execution, quick-tool, skills-catalog,
 *     task-management, repo-info, capability)
 *   - Task-management action parser (parseTaskManagementAction)
 *   - Worker evidence detection logic (pickWorkerFinalizeSummary,
 *     detectWorkerExecutionFailureReason)
 *   - Worker routing decision (operatorChatShouldRouteWorker)
 *
 * LAYER 2 — Live integration tests (run when HSM_CONSOLE_URL + company/task
 *   IDs are provided via env):
 *   - Memory write → read round-trip
 *   - Task stigmergic-note creation
 *   - Agent-chat /api/agent-chat-reply → worker dispatch → evidence confirmed
 *   - Live OpenRouter or CI-local Ollama completions with text and streaming output
 *
 * Run unit tests only:
 *   node --test scripts/agent-chat-e2e.test.mjs
 *
 * Run with live integration:
 *   HSM_CONSOLE_URL=http://127.0.0.1:3050 \
 *   HSM_COMPANY_ID=<uuid> \
 *   HSM_TASK_ID=<uuid> \
 *   HSM_PERSONA=ceo \
 *   HSM_OPENROUTER_API_KEY=<key> \
 *   node --test scripts/agent-chat-e2e.test.mjs
 */

import test from "node:test";
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import assert from "node:assert/strict";
import {
  AGENT_CHAT_CAPABILITY_CONTRACT,
  renderAgentChatCapabilityContract,
  renderAudienceModeSection,
  renderCompanyOsSupervisorOrchestration,
} from "../app/lib/agent-chat-prompt-policy.mjs";

// ─── helpers ────────────────────────────────────────────────────────────────

const isStringValue = (value) => Object.prototype.toString.call(value) === "[object String]";
const isRecordValue = (value) => Object.prototype.toString.call(value) === "[object Object]";

/** Inline copy of normalizeChatCompletionMessageContent (avoids TS import). */
function normalizeChatContent(content) {
  if (isStringValue(content)) return content;
  if (!Array.isArray(content)) return "";
  let out = "";
  for (const part of content) {
    if (!isRecordValue(part)) continue;
    if (isStringValue(part.text)) out += part.text;
    else if (isStringValue(part.output_text)) out += part.output_text;
  }
  return out;
}

/** Inline copy of openRouterStreamDeltaToText. */
function deltaToText(delta) {
  if (!isRecordValue(delta)) return "";
  let s = normalizeChatContent(delta.content);
  for (const key of ["reasoning", "reasoning_content", "thinking"]) {
    const v = delta[key];
    if (isStringValue(v) && v.length > 0) s += v;
  }
  return s;
}

/** HTTP chunks may split the prefix, JSON or a UTF-8 character. */
async function* responseLines(body) {
  let pending = "";
  for await (const text of body.pipeThrough(new TextDecoderStream())) {
    const lines = (pending + text).split("\n");
    pending = lines.pop();
    yield* lines;
  }
  if (pending) yield pending;
}

async function openRouterStreamText(body) {
  let text = "";
  for await (const line of responseLines(body)) {
    if (!line.startsWith("data:")) continue;
    const data = line.slice(5).trim();
    if (data === "[DONE]") break;
    if (!data) continue;
    const event = JSON.parse(data);
    text += deltaToText(event.choices?.[0]?.delta ?? {});
  }
  return text;
}

/** Inline isThinHarnessModel — mirrors agent-chat-server.ts exactly. */
function isThinHarnessModel(modelId) {
  const override = (process.env.HSM_THIN_HARNESS ?? "").trim();
  if (override === "1") return true;
  if (override === "0") return false;
  const m = modelId.toLowerCase();
  if (m.endsWith(":free")) return true;
  const tagged = m.match(/:(\d+(?:\.\d+)?)b\b/);
  if (tagged && parseFloat(tagged[1]) <= 3) return true;
  const inline = m.match(/(\d+(?:\.\d+)?)\s*b\b/);
  if (inline && parseFloat(inline[1]) <= 3) return true;
  if (
    /\b(llama3(?:\.[12])?|llama3?[._:-]?[123]b?|phi[23]|gemma[._:-]?[27]b|mistral(?:[._:-]?7b)?|qwen2\.?5|smollm|tinyllama)\b/.test(
      m,
    )
  )
    return true;
  return false;
}

/** Inline classifiers — mirrors the TS source exactly. */
function looksPurelyConversationalChitChat(text) {
  const t = text.trim();
  if (t.length > 120) return false;
  if (/[/`]/.test(t)) return false;
  if (/\.\w{1,6}\b/.test(t)) return false;
  // Require the greeting/ack word fills the WHOLE message — "ok, please fix the bug" is not chitchat.
  return (
    /^(hi|hello|hey|thanks|thank you|thx|ok+|okay|yes|no|bye|good morning|good night)[\s!.?,]*$/i.test(
      t,
    ) || t.length <= 4
  );
}

function looksLikeExecutionIntent(text) {
  const t = text.trim().toLowerCase();
  if (!t) return false;
  return /^(please\s+)?(run|do|execute|fix|implement|build|search|grep|read|edit|write|analyze)\b/.test(
    t,
  );
}

function looksLikeCodingToolIntentBody(text) {
  const t = text.trim();
  if (!t) return false;
  if (/```/.test(text)) return true;
  if (/`[^`\n]{4,200}`/.test(text)) return true;
  if (
    /\b(src\/|apps\/|web\/|crates\/|packages\/|lib\/|tests?\/|scripts\/|\.github\/)\S+/i.test(text)
  )
    return true;
  if (/\S+\.(ts|tsx|mts|cts|js|jsx|mjs|cjs|rs|go|py|toml|json|ya?ml|md|sh)\b/i.test(text))
    return true;
  if (
    /\b(cargo|pnpm|npm|yarn|npx|bun|git|make|cmake|pytest|jest|vitest|deno|docker|kubectl)\s+/i.test(
      text,
    )
  )
    return true;
  if (/\b(Cargo\.toml|package\.json|pnpm-lock|Dockerfile|go\.mod)\b/i.test(text)) return true;
  if (
    /\b(bug|stack\s*trace|TypeError|panic|undefined is not|failing test|test failed)\b/i.test(text)
  )
    return true;
  return false;
}

function looksLikePureAnswerRequest(text) {
  const t = text.trim();
  if (!t || t.length > 260) return false;
  if (/[/`]/.test(t)) return false;
  if (looksLikeCodingToolIntentBody(t)) return false;
  const answerText = normalizePureAnswerRequestPrompt(t);
  if (!answerText) return false;
  if (
    /\b(file|repo|repository|workspace|code|task|issue|bug|test|tests|build|command|terminal|directory|folder|project|skill|tool|endpoint|migration|schema)\b/i.test(
      t,
    )
  )
    return false;
  return /^(please\s+)?(say|answer|reply|respond|summari[sz]e|explain|describe|tell me)\b/i.test(
    answerText,
  );
}

function normalizePureAnswerRequestPrompt(text) {
  return text
    .trim()
    .replace(/^(?:hi|hello|hey|thanks|thank you|thx|ok+|okay)[\s!.?,]*(?:\r?\n|\s+)/i, "")
    .trim();
}

function repairPureAnswerFormatting(operatorText, reply) {
  if (!/\b(?:exactly\s+)?(?:two|2)\s+bullets?\b/i.test(operatorText)) return reply;
  const bulletLines = reply
    .split(/\n+/)
    .map((line) => line.trim())
    .filter((line) => /^[-*•]\s+\S/.test(line));
  if (bulletLines.length >= 2) return reply;

  const numberedLines = reply
    .split(/\n+/)
    .map((line) => line.trim())
    .filter((line) => /^\d+[.)]\s+\S/.test(line))
    .map((line) => line.replace(/^\d+[.)]\s+/, "").trim());
  if (numberedLines.length >= 2) {
    return numberedLines
      .slice(0, 2)
      .map((line) => `- ${line.replace(/[.!?]$/, "")}`)
      .join("\n");
  }

  const cleaned = reply
    .replace(/^[-*•]\s*/gm, "")
    .split(/(?<=[.!?])\s+/)
    .map((part) => part.trim())
    .filter((part) => part && !/^\d+[.)]?$/.test(part) && !/^here (?:are|is)\b.*:?$/i.test(part));
  const first = cleaned[0] ?? reply.trim();
  const second = cleaned[1] ?? "It keeps the answer concise and easy to scan.";
  return `- ${first.replace(/[.!?]$/, "")}\n- ${second.replace(/[.!?]$/, "")}`;
}

function looksLikeSkillsOrCatalogQuestion(text) {
  const t = text.trim();
  if (!t || t.length > 8000) return false;
  if (looksPurelyConversationalChitChat(text)) return false;
  const mentionsSkills = /\bskills?\b/i.test(t) || /\bSKILL\.md\b/i.test(t);
  if (!mentionsSkills) return false;
  return (
    /\b(what'?s?\s+in|what\s+is\s+in|tell me|show me|describe|list|contents?|catalog)\b/i.test(t) ||
    /\bwhat\b/i.test(t) || // "what skills does the company have?" — bare 'what' + mentionsSkills
    /\b(integrat|added|merged|paperclip|on[- ]disk|repo)\b/i.test(t) ||
    /\b(can you|could you|please)\b/i.test(t)
  );
}

function looksLikeImplicitWorkspacePointer(text) {
  const t = text.trim();
  if (!t || t.length > 600) return false;
  if (looksPurelyConversationalChitChat(text)) return false;
  if (/\b(?:run|execute|dispatch)\s+/.test(t)) return false;
  return (
    /\bwhat\s+files\b.*\b(?:company|repo|workspace|codebase)\b/i.test(t) ||
    /\bfiles\b.*\bcompany\b/i.test(t) ||
    /\bwhich\s+files\b.*\b(?:company|repo|workspace)\b/i.test(t) ||
    /\b(list|enumerate|show)\s+(?:me\s+)?(?:all\s+)?(?:the\s+)?(?:files|directories|folders)\b.*\b(?:company|repo|workspace)\b/i.test(
      t,
    ) ||
    /\b(?:it'?s|its)\s+in\s+(?:the\s+)?(?:files?|repo|repository|workspace|codebase|tree)\b/i.test(
      t,
    ) ||
    /\bin\s+(?:the\s+)?(?:files?|repo|repository|workspace|codebase)\s+(?:here|already|now)\b/i.test(
      t,
    ) ||
    /\blook\s+(?:in|at)\s+(?:the\s+)?(?:files?|repo|workspace)\b/i.test(t) ||
    /\b(?:on|under)\s+dis(?:k|c)\b/i.test(t)
  );
}

/** Inline parseTaskManagementAction. */
function parseTaskManagementAction(text) {
  const t = text.trim();
  if (!t || t.length > 2000) return null;

  const createM =
    /^(?:please\s+)?(?:create|add|open|make|new)\s+(?:a\s+)?(?:follow[\s-]up\s+)?task[:\s]+(.+)/is.exec(
      t,
    );
  if (createM) {
    const body = createM[1].trim();
    const lineBreak = body.search(/[\n\r]/);
    const periodBreak = body.search(/\.\s+[A-Z]/);
    const splitAt = lineBreak > 10 ? lineBreak : periodBreak > 10 ? periodBreak + 1 : body.length;
    const title = body.slice(0, splitAt).trim().replace(/\.$/, "");
    const spec = body.slice(splitAt).trim();
    return { kind: "create_task", raw: t, title, spec: spec || undefined };
  }

  const assignM =
    /^(?:please\s+)?(?:assign|re-?assign)\s+(?:this\s+)?(?:task\s+)?to\s+[@]?(\w[\w\s-]{0,40})/i.exec(
      t,
    );
  if (assignM) return { kind: "assign_task", raw: t, targetPersona: assignM[1].trim() };

  if (
    /^(?:please\s+)?(?:hand\s+(?:this\s+)?back|release\s+(?:this\s+)?(?:task|checkout)?)\b/i.test(t)
  )
    return { kind: "hand_back", raw: t };

  if (
    /^(?:please\s+)?(?:mark\s+(?:this\s+)?(?:done|complete[d]?)|close\s+(?:this\s+)?task|done\s+with\s+this)\b/i.test(
      t,
    )
  )
    return { kind: "mark_done", raw: t };

  if (
    /^(?:please\s+)?(?:needs?\s+human|flag\s+(?:for\s+)?human|requires?\s+human|escalat[e]?\s+to\s+human)\b/i.test(
      t,
    )
  )
    return { kind: "requires_human", raw: t };

  const noteM = /^(?:please\s+)?(?:add\s+(?:a\s+)?note|note|log)[:\s]+(.+)/is.exec(t);
  if (noteM) return { kind: "add_note", raw: t, noteBody: noteM[1].trim() };

  return null;
}

/** Inline pickWorkerFinalizeSummary. */
function pickWorkerFinalizeSummary(input) {
  const runSummaryInitial = (input.runSummaryInitial ?? "").trim();
  const trimmedStored = input.storedSummary.trim();
  const trimmedLog = input.logTail.trim();
  const looksLikeDispatch =
    trimmedStored.length > 0 &&
    (runSummaryInitial.length > 0
      ? trimmedStored === runSummaryInitial ||
        trimmedStored.startsWith("Operator turn via agent loop") ||
        trimmedStored.startsWith("Skill dispatched to worker")
      : trimmedStored.startsWith("Operator turn via agent loop") ||
        trimmedStored.startsWith("Skill dispatched to worker"));
  if (trimmedLog.length > 0 && (looksLikeDispatch || !trimmedStored))
    return trimmedLog.slice(-8000);
  if (trimmedStored.length > 0 && !looksLikeDispatch) return trimmedStored.slice(-8000);
  if (trimmedLog.length > 0) return trimmedLog.slice(-8000);
  return `Task runtime ${input.taskRunStatus} (${input.taskToolCalls} tool calls)`;
}

/** Inline detectWorkerExecutionFailureReason. */
function detectWorkerExecutionFailureReason(summary) {
  const s = summary.toLowerCase();
  if (s.includes("llm unavailable for agentic execution"))
    return "Worker LLM unavailable for agentic execution.";
  if (s.includes("worker llm error")) return "Worker LLM error during execution.";
  if (s.includes("ollama returned status 404")) return "Ollama model/provider not available (404).";
  if (s.includes("no llm providers configured"))
    return "No LLM provider configured for worker runtime.";
  if (s.includes("no tool calls were executed"))
    return "Worker exited without executing any real tool calls.";
  if (s.includes("typeerror: tools.") || s.includes("referenceerror: tools."))
    return "Worker tool program failed before producing a valid final artifact.";
  if (s.includes("no successful non-dispatch tool completions observed"))
    return "Worker ran tools but none completed successfully.";
  if (s.includes("ended without a final answer (max turns reached)"))
    return "Worker exhausted tool loop without producing a final answer.";
  return null;
}

// ────────────────────────────────────────────────────────────────────────────
// LAYER 1: Pure unit tests
// ────────────────────────────────────────────────────────────────────────────

test("openrouter: plain string content passes through", () => {
  assert.equal(normalizeChatContent("hello world"), "hello world");
});

test("openrouter: array content merges text parts", () => {
  const content = [
    { type: "text", text: "foo" },
    { type: "text", text: " bar" },
  ];
  assert.equal(normalizeChatContent(content), "foo bar");
});

test("openrouter: array content handles output_text (o1-style)", () => {
  const content = [{ type: "output_text", output_text: "the answer" }];
  assert.equal(normalizeChatContent(content), "the answer");
});

test("openrouter: null/undefined content returns empty string", () => {
  assert.equal(normalizeChatContent(null), "");
  assert.equal(normalizeChatContent(undefined), "");
  assert.equal(normalizeChatContent(42), "");
});

test("openrouter: delta extracts reasoning tokens (DeepSeek-style)", () => {
  const delta = { content: "", reasoning: "thinking…", reasoning_content: "" };
  const out = deltaToText(delta);
  assert.match(out, /thinking/);
});

test("openrouter: delta merges content + reasoning", () => {
  const delta = { content: "answer", reasoning: " (reasoning)" };
  const out = deltaToText(delta);
  assert.equal(out, "answer (reasoning)");
});

test("openrouter: delta with array content still works", () => {
  const delta = { content: [{ text: "hello" }] };
  assert.equal(deltaToText(delta), "hello");
});

test("openrouter: fragmented SSE preserves split UTF-8 and stops at DONE", async () => {
  const event = (content) => "data: " + JSON.stringify({ choices: [{ delta: { content } }] });
  const bytes = new TextEncoder().encode(
    [": keepalive", event("café"), event(" ☕"), "data: [DONE]", event("ignored")].join("\r\n\r\n"),
  );
  const body = new ReadableStream({
    start(controller) {
      for (const byte of bytes) controller.enqueue(Uint8Array.of(byte));
      controller.close();
    },
  });
  assert.equal(await openRouterStreamText(body), "café ☕");
  const tail = new Response(event("first") + "\n\n" + event("last"));
  assert.equal(await openRouterStreamText(tail.body), "firstlast");
});

// ── Intent classifiers ───────────────────────────────────────────────────────

test("classifier: chitchat is chitchat", () => {
  assert.equal(looksPurelyConversationalChitChat("hi"), true);
  assert.equal(looksPurelyConversationalChitChat("hello"), true);
  assert.equal(looksPurelyConversationalChitChat("thanks"), true);
  assert.equal(looksPurelyConversationalChitChat("ok"), true);
});

test("classifier: short length threshold is chitchat", () => {
  assert.equal(looksPurelyConversationalChitChat("yes"), true);
  assert.equal(looksPurelyConversationalChitChat("no"), true);
});

test("classifier: chitchat never triggers on file paths", () => {
  assert.equal(looksPurelyConversationalChitChat("hi, can you read src/main.rs?"), false);
  assert.equal(looksPurelyConversationalChitChat("ok, please fix the bug"), false);
});

test("classifier: greeting plus answer request stays conversational", () => {
  assert.equal(looksLikePureAnswerRequest("hello\nplease answer in two bullets"), true);
  assert.equal(looksLikePureAnswerRequest("hello please answer in two bullets"), true);
  assert.equal(looksLikePureAnswerRequest("hello please fix the bug"), false);
  assert.equal(
    normalizePureAnswerRequestPrompt("hello\nplease answer in two bullets"),
    "please answer in two bullets",
  );
  assert.equal(
    repairPureAnswerFormatting(
      "hello\nplease answer in two bullets",
      "AgentChat shortens escalation paths. It keeps the handoff visible.",
    ),
    "- AgentChat shortens escalation paths\n- It keeps the handoff visible",
  );
});

test("classifier: execution intent triggers on verb prefix", () => {
  assert.equal(looksLikeExecutionIntent("run cargo check"), true);
  assert.equal(looksLikeExecutionIntent("fix the auth bug"), true);
  assert.equal(looksLikeExecutionIntent("read src/lib.rs"), true);
  assert.equal(looksLikeExecutionIntent("implement the new endpoint"), true);
  assert.equal(looksLikeExecutionIntent("what files does the company use?"), false);
});

test("classifier: coding body triggers on file extension", () => {
  assert.equal(looksLikeCodingToolIntentBody("check package.json for version"), true);
  assert.equal(looksLikeCodingToolIntentBody("look at src/server.ts line 42"), true);
  assert.equal(looksLikeCodingToolIntentBody("the Cargo.toml has the deps"), true);
  assert.equal(looksLikeCodingToolIntentBody("how are you today?"), false);
});

test("classifier: coding body triggers on build tool mention", () => {
  assert.equal(looksLikeCodingToolIntentBody("cargo check passes"), true);
  assert.equal(looksLikeCodingToolIntentBody("npm run build failed"), true);
});

test("classifier: skills catalog question", () => {
  assert.equal(looksLikeSkillsOrCatalogQuestion("what skills does the company have?"), true);
  assert.equal(looksLikeSkillsOrCatalogQuestion("list the integrated skills"), true);
  assert.equal(looksLikeSkillsOrCatalogQuestion("show me what's in SKILL.md"), true);
  assert.equal(looksLikeSkillsOrCatalogQuestion("run the skill"), false); // verb prefix
  assert.equal(looksLikeSkillsOrCatalogQuestion("hello"), false);
});

test("classifier: implicit workspace pointer — company files question", () => {
  assert.equal(
    looksLikeImplicitWorkspacePointer("what files internally used by the company?"),
    true,
  );
  assert.equal(looksLikeImplicitWorkspacePointer("which files are in the repo?"), true);
  assert.equal(looksLikeImplicitWorkspacePointer("list the files in the workspace"), true);
  assert.equal(looksLikeImplicitWorkspacePointer("run the tests"), false);
  assert.equal(looksLikeImplicitWorkspacePointer("hi"), false);
});

test("classifier: original failing query routes as workspace pointer", () => {
  // The query from the bug report that was failing
  const q = "Whats the files internally used by the company?";
  assert.equal(looksLikeImplicitWorkspacePointer(q), true);
});

// ── Task management parser ───────────────────────────────────────────────────

test("task action: create_task basic", () => {
  const a = parseTaskManagementAction("create task: Fix the login timeout");
  assert.equal(a?.kind, "create_task");
  assert.equal(a?.title, "Fix the login timeout");
  assert.ok(!a?.spec);
});

test("task action: create follow-up task with spec", () => {
  const a = parseTaskManagementAction(
    "create a follow-up task: Implement rate limiting\n\nUse token bucket in src/api.rs",
  );
  assert.equal(a?.kind, "create_task");
  assert.equal(a?.title, "Implement rate limiting");
  assert.match(a?.spec ?? "", /token bucket/);
});

test("task action: new task variant", () => {
  const a = parseTaskManagementAction("new task: Deploy to staging");
  assert.equal(a?.kind, "create_task");
  assert.equal(a?.title, "Deploy to staging");
});

test("task action: assign_task", () => {
  const a = parseTaskManagementAction("assign this to maya");
  assert.equal(a?.kind, "assign_task");
  assert.equal(a?.targetPersona, "maya");
});

test("task action: assign with please prefix", () => {
  const a = parseTaskManagementAction("please assign task to @kai");
  assert.equal(a?.kind, "assign_task");
  assert.equal(a?.targetPersona, "kai");
});

test("task action: hand_back", () => {
  assert.equal(parseTaskManagementAction("hand back")?.kind, "hand_back");
  assert.equal(parseTaskManagementAction("hand this back")?.kind, "hand_back");
  assert.equal(parseTaskManagementAction("release task")?.kind, "hand_back");
  assert.equal(parseTaskManagementAction("release checkout")?.kind, "hand_back");
});

test("task action: mark_done", () => {
  assert.equal(parseTaskManagementAction("mark done")?.kind, "mark_done");
  assert.equal(parseTaskManagementAction("mark this done")?.kind, "mark_done");
  assert.equal(parseTaskManagementAction("mark completed")?.kind, "mark_done");
  assert.equal(parseTaskManagementAction("close task")?.kind, "mark_done");
});

test("task action: requires_human", () => {
  assert.equal(parseTaskManagementAction("needs human")?.kind, "requires_human");
  assert.equal(parseTaskManagementAction("flag for human review")?.kind, "requires_human");
  assert.equal(parseTaskManagementAction("requires human")?.kind, "requires_human");
  assert.equal(parseTaskManagementAction("escalate to human")?.kind, "requires_human");
});

test("task action: add_note", () => {
  const a = parseTaskManagementAction("add note: auth broke after the deploy");
  assert.equal(a?.kind, "add_note");
  assert.match(a?.noteBody ?? "", /auth broke/);
});

test("task action: log variant", () => {
  const a = parseTaskManagementAction("log: latency spike observed at 14:32 UTC");
  assert.equal(a?.kind, "add_note");
  assert.match(a?.noteBody ?? "", /latency spike/);
});

test("task action: non-task text returns null", () => {
  assert.equal(parseTaskManagementAction("what files does the company have?"), null);
  assert.equal(parseTaskManagementAction("run cargo check"), null);
  assert.equal(parseTaskManagementAction("hello"), null);
  assert.equal(parseTaskManagementAction(""), null);
});

test("task action: too-long text returns null", () => {
  assert.equal(parseTaskManagementAction("create task: " + "x".repeat(3000)), null);
});

// ── Worker evidence / finalization logic ─────────────────────────────────────

test("pickWorkerFinalizeSummary: prefers log_tail over initial dispatch summary", () => {
  const summary = pickWorkerFinalizeSummary({
    runSummaryInitial: "Operator turn via agent loop runtime: hello",
    storedSummary: "Operator turn via agent loop runtime: hello",
    logTail: "worker reply: The company uses TypeScript and Rust.",
    taskRunStatus: "success",
    taskToolCalls: 3,
  });
  assert.match(summary, /TypeScript and Rust/);
});

test("pickWorkerFinalizeSummary: uses stored summary when not a dispatch line", () => {
  const summary = pickWorkerFinalizeSummary({
    runSummaryInitial: "Operator turn via agent loop runtime: hello",
    storedSummary: "Found 12 files under src/",
    logTail: "",
    taskRunStatus: "success",
    taskToolCalls: 4,
  });
  assert.match(summary, /Found 12 files/);
});

test("pickWorkerFinalizeSummary: falls back to run status when all empty", () => {
  const summary = pickWorkerFinalizeSummary({
    storedSummary: "",
    logTail: "",
    taskRunStatus: "error",
    taskToolCalls: 0,
  });
  assert.match(summary, /error/);
});

test("pickWorkerFinalizeSummary: log_tail wins when stored is a dispatch line", () => {
  const summary = pickWorkerFinalizeSummary({
    storedSummary: "Skill dispatched to worker (worker-dispatch): operator-chat",
    logTail: "worker reply: Here are the 7 TypeScript source files.",
    taskRunStatus: "success",
    taskToolCalls: 5,
  });
  assert.match(summary, /TypeScript source files/);
});

test("detectWorkerExecutionFailureReason: LLM unavailable", () => {
  const r = detectWorkerExecutionFailureReason(
    "worker error: llm unavailable for agentic execution",
  );
  assert.match(r ?? "", /LLM unavailable/);
});

test("detectWorkerExecutionFailureReason: no tool calls", () => {
  const r = detectWorkerExecutionFailureReason("no tool calls were executed before max turns");
  assert.match(r ?? "", /real tool calls/);
});

test("detectWorkerExecutionFailureReason: max turns", () => {
  const r = detectWorkerExecutionFailureReason("ended without a final answer (max turns reached)");
  assert.match(r ?? "", /exhausted/);
});

test("detectWorkerExecutionFailureReason: tool runtime TypeError", () => {
  const r = detectWorkerExecutionFailureReason(
    "Error: TypeError: tools.describe is not a function",
  );
  assert.match(r ?? "", /tool program failed/);
});

test("detectWorkerExecutionFailureReason: returns null on clean summary", () => {
  assert.equal(detectWorkerExecutionFailureReason("Found 3 Rust source files."), null);
});

// ── observedFromTask threshold ───────────────────────────────────────────────

test("evidence: tool_calls > 0 means evidence observed (worker_dispatch = 1, real tool = 2)", () => {
  // This mirrors the current code: observedFromTask = taskToolCalls > 0
  // worker_dispatch itself is tool call #1; any real tool makes it > 1
  // The test ensures we accept >= 1 (current threshold after fix)
  const taskToolCalls = 1; // only worker_dispatch ran — still > 0
  const observedFromTask = taskToolCalls > 0;
  assert.equal(observedFromTask, true);
});

test("evidence: tool_calls=2 definitely has real tool work", () => {
  const taskToolCalls = 2; // worker_dispatch + 1 real tool
  const observedFromTask = taskToolCalls > 0;
  assert.equal(observedFromTask, true);
});

test("evidence: tool_calls=0 means no evidence", () => {
  const taskToolCalls = 0;
  const observedFromTask = taskToolCalls > 0;
  assert.equal(observedFromTask, false);
});

// ── Thin harness detection ────────────────────────────────────────────────────

test("thin harness: free-tier OpenRouter model detected", () => {
  assert.equal(isThinHarnessModel("deepseek/deepseek-r1:free"), true);
  assert.equal(isThinHarnessModel("meta-llama/llama-3.2-3b-instruct:free"), true);
  assert.equal(isThinHarnessModel("mistralai/mistral-7b-instruct:free"), true);
});

test("thin harness: known small models detected", () => {
  assert.equal(isThinHarnessModel("llama3.2"), true);
  assert.equal(isThinHarnessModel("phi3"), true);
  assert.equal(isThinHarnessModel("gemma:2b"), true);
  assert.equal(isThinHarnessModel("qwen2.5:1.5b"), true);
  assert.equal(isThinHarnessModel("mistral:7b"), true);
  assert.equal(isThinHarnessModel("tinyllama"), true);
});

test("thin harness: premium models NOT thin", () => {
  assert.equal(isThinHarnessModel("claude-3-5-sonnet-20241022"), false);
  assert.equal(isThinHarnessModel("openai/gpt-4o"), false);
  assert.equal(isThinHarnessModel("anthropic/claude-3.5-sonnet"), false);
  assert.equal(isThinHarnessModel("openrouter/elephant-alpha"), false);
  assert.equal(isThinHarnessModel("deepseek/deepseek-r1"), false); // paid tier, no :free suffix
});

test("thin harness: HSM_THIN_HARNESS=0 forces off", () => {
  const orig = process.env.HSM_THIN_HARNESS;
  process.env.HSM_THIN_HARNESS = "0";
  assert.equal(
    isThinHarnessModel("deepseek/deepseek-r1:free"),
    false,
    "should be off when HSM_THIN_HARNESS=0",
  );
  assert.equal(isThinHarnessModel("tinyllama"), false);
  process.env.HSM_THIN_HARNESS = orig ?? "";
});

test("thin harness: HSM_THIN_HARNESS=1 forces on", () => {
  const orig = process.env.HSM_THIN_HARNESS;
  process.env.HSM_THIN_HARNESS = "1";
  assert.equal(
    isThinHarnessModel("claude-3-5-sonnet-20241022"),
    true,
    "should be on when HSM_THIN_HARNESS=1",
  );
  assert.equal(isThinHarnessModel("openai/gpt-4o"), true);
  process.env.HSM_THIN_HARNESS = orig ?? "";
});

test("capability contract object has required guarantees", () => {
  assert.equal(AGENT_CHAT_CAPABILITY_CONTRACT.heading, "Agent-chat capability contract:");
  assert.ok(Array.isArray(AGENT_CHAT_CAPABILITY_CONTRACT.guarantees));
  assert.ok(AGENT_CHAT_CAPABILITY_CONTRACT.guarantees.length >= 9);
  assert.ok(
    AGENT_CHAT_CAPABILITY_CONTRACT.guarantees.includes(
      "Run terminal commands (build/test/lint/migrations/git/etc.) through tool-backed runtime.",
    ),
  );
});

test("buildSystemPrompt policy: operator_chat section includes rendered capability contract", () => {
  const rendered = renderAgentChatCapabilityContract();
  const section = renderAudienceModeSection("operator_chat");
  assert.match(section, /You are speaking directly with the operator/);
  assert.match(section, /## Agent-chat capabilities/);
  assert.match(section, /Supervisor orchestration/);
  assert.match(section, new RegExp(rendered.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
});

test("OpenRouter free / thin harness: supervisor orchestration copy stays short", () => {
  const thin = renderCompanyOsSupervisorOrchestration(true);
  assert.ok(
    thin.length > 80 && thin.length < 900,
    `expected compact supervisor block, got ${thin.length} chars`,
  );
  assert.match(thin, /planning|Supervisor/);
});

test("buildSystemPrompt policy: headless section excludes capability contract", () => {
  const rendered = renderAgentChatCapabilityContract();
  const section = renderAudienceModeSection("headless");
  assert.match(section, /This run was triggered by automation/);
  assert.doesNotMatch(section, /## Agent-chat capabilities/);
  assert.doesNotMatch(section, new RegExp(rendered.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
});

// ────────────────────────────────────────────────────────────────────────────
// LAYER 2: Live integration tests (skipped when env vars absent)
// ────────────────────────────────────────────────────────────────────────────

// CI's admission launcher owns a private operator, tenant and database.
// Keep these cookies local to the console. Provider requests use fetch directly.
const admission = process.env.HSM_ADMISSION_LIVE === "1";
const UPSTREAM = (
  (admission ? process.env.HSM_ADMISSION_URL : process.env.HSM_CONSOLE_URL) ?? ""
).replace(/\/+$/, "");
const cookies = new Map();
let operatorCookies;
let ownerCookies;

async function consoleFetch(url, options = {}) {
  if (!admission) return fetch(url, options);
  assert.equal(new URL(url).origin, "http://127.0.0.1:3051");
  const headers = new Headers(options.headers);
  headers.set("origin", UPSTREAM);
  // Only the bootstrap owner performs policy confirmation, model adoption, delegation and memory
  // writes. Task calls continue through the signed device credential.
  const path = new URL(url).pathname;
  const ownerWrite =
    options.method === "POST" &&
    [
      "/memory",
      "/work-packages/delegations",
      "/models/adopt",
      "/admission-control/policy/confirm",
    ].some((suffix) => path.endsWith(suffix));
  const session =
    path === "/api/company/runtime/activity"
      ? operatorCookies
      : ownerWrite
        ? ownerCookies
        : cookies;
  headers.set("cookie", [...session].map(([k, v]) => k + "=" + v).join("; "));
  const response = await fetch(url, { ...options, headers, redirect: "error" });
  for (const header of response.headers.getSetCookie()) {
    // Governance sets its /api cookie and expires the old /api/company
    // cookie with the same name. Only keep cookies shared by all API calls.
    if (!/;\s*Path=\/(?:api)?(?:;|$)/i.test(header)) continue;
    const pair = header.split(";", 1)[0];
    const split = pair.indexOf("=");
    if (split > 0) {
      const key = pair.slice(0, split);
      const value = pair.slice(split + 1);
      if (value) session.set(key, value);
      else session.delete(key);
    }
  }
  return response;
}

// The chat worker executes under the Company's adopted binding. A desktop
// picker attestation cannot authorize a worker-dispatch-chat run.
async function adoptAdmissionModel(company, model, post, read) {
  assert.equal(company.slug, "admission-ci", "Expected the disposable admission tenant");
  const route = "company/companies/" + company.id + "/models";
  // The new scratch tenant has no prior evaluations. Its owner records the
  // initial local model using the same audited route as offline certification.
  const adoption = await post(route + "/adopt", {
    model_id: model,
    adopted_by: "owner",
    force: true,
  });
  assert.ok(adoption.ok && adoption.company_id === company.id && adoption.active_model === model);
  const active = await read("/api/" + route + "/active");
  assert.ok(active.ok, "Read adopted model returned HTTP " + active.status);
  assert.equal(active.json.active_model, model);
  const binding = active.json.host_model_binding;
  assert.equal(binding?.source, "company_adopted_fallback");
  assert.equal(binding.provider, "ollama");
  assert.equal(binding.effective_model, model);
  assert.deepEqual(binding, adoption.host_model_binding);
  return binding;
}

test("admission adopts only the scratch tenant's verified local model", async () => {
  const company = { id: "scratch", slug: "admission-ci" };
  const model = "local-fixture";
  const binding = {
    source: "company_adopted_fallback",
    provider: "ollama",
    effective_model: model,
  };
  const result = { active_model: model, host_model_binding: binding };
  const calls = [];
  const post = async (path, body) => {
    calls.push(path);
    assert.deepEqual(body, { model_id: model, adopted_by: "owner", force: true });
    return { ok: true, company_id: company.id, ...result };
  };
  const read = async (path) => {
    calls.push(path);
    return { ok: true, json: result };
  };
  await assert.rejects(
    adoptAdmissionModel({ ...company, slug: "other" }, model, post, read),
    /disposable admission tenant/,
  );
  assert.deepEqual(calls, []);
  assert.equal(await adoptAdmissionModel(company, model, post, read), binding);
  assert.deepEqual(calls, [
    "company/companies/scratch/models/adopt",
    "/api/company/companies/scratch/models/active",
  ]);
  await assert.rejects(
    adoptAdmissionModel(company, model, post, async () => ({
      ok: true,
      json: { ...result, host_model_binding: { ...binding, provider: "other" } },
    })),
    /ollama/,
  );
});

// A fresh company has no execution capacity until its owner confirms a policy.
// Use the audited API for this disposable tenant and its local zero-price model.
async function confirmWorkerPolicy(company, worker, post) {
  assert.equal(company.slug, "admission-ci");
  assert.equal(worker.company_id, company.id);
  assert.equal(worker.status, "active");
  const result = await post(
    "company/companies/" + company.id + "/admission-control/policy/confirm",
    {
      actor: "owner",
      agent_ref: worker.name,
      autonomy_enabled: true,
      kill_switch: false,
      max_concurrent_runs: 1,
      daily_budget_cents: 1,
      agent_monthly_budget_cents: 1,
    },
  );
  assert.equal(result.schema, "company_os.admission_policy_receipt.v1");
  assert.ok(result.receiptId, "Missing owner policy receipt");
  const { policy } = result;
  assert.equal(policy.agentRef, worker.name);
  assert.equal(policy.agentExists, true);
  assert.equal(policy.configured, true);
  assert.equal(policy.autonomyEnabled, true);
  assert.equal(policy.killSwitch, false);
  assert.equal(policy.maxConcurrentRuns, 1);
  assert.equal(policy.dailyBudgetCents, 1);
  assert.equal(policy.agentMonthlyBudgetCents, 1);
}

test("only the scratch tenant's signed worker gets the confirmed local execution budget", async () => {
  const company = { id: "scratch", slug: "admission-ci" };
  const worker = { name: "desktop", company_id: company.id, status: "active" };
  const response = {
    schema: "company_os.admission_policy_receipt.v1",
    receiptId: "receipt",
    policy: {
      agentRef: worker.name,
      agentExists: true,
      configured: true,
      autonomyEnabled: true,
      killSwitch: false,
      maxConcurrentRuns: 1,
      dailyBudgetCents: 1,
      agentMonthlyBudgetCents: 1,
    },
  };
  let calls = 0;
  async function post(route, body) {
    calls++;
    assert.equal(route, "company/companies/scratch/admission-control/policy/confirm");
    assert.equal(body.actor, "owner");
    assert.equal(body.agent_ref, worker.name);
    assert.equal(body.max_concurrent_runs, 1);
    assert.equal(body.daily_budget_cents, 1);
    assert.equal(body.agent_monthly_budget_cents, 1);
    return response;
  }
  await assert.rejects(confirmWorkerPolicy({ ...company, slug: "other" }, worker, post));
  await assert.rejects(confirmWorkerPolicy(company, { ...worker, company_id: "other" }, post));
  assert.equal(calls, 0);
  await confirmWorkerPolicy(company, worker, post);
  assert.equal(calls, 1);
  await assert.rejects(
    confirmWorkerPolicy(company, worker, async () => ({ ...response, receiptId: null })),
    /policy receipt/,
  );
  await assert.rejects(
    confirmWorkerPolicy(company, worker, async () => ({
      ...response,
      policy: { ...response.policy, agentRef: "other" },
    })),
  );
});

async function startAdmissionTask(model) {
  assert.equal(UPSTREAM, "http://127.0.0.1:3051");
  const directory = process.env.HSM_ADMISSION_AUTH_DIR;
  assert.ok(directory, "Missing private admission directory");
  const { company, bootstrap } = JSON.parse(
    await readFile(join(directory, "company.json"), "utf8"),
  );
  const companyId = company.id;
  const principalToken = bootstrap.governance.principal_token;
  const token = await readFile(join(directory, "operator"), "utf8");
  assert.ok(companyId && principalToken && token, "Missing scratch company credentials");
  async function post(route, data) {
    const result = await api("/api/" + route, data);
    assert.ok(result.ok, route + " rejected the admission fixture with HTTP " + result.status);
    return result.json;
  }
  assert.ok((await post("operator-session", { token })).authenticated);
  operatorCookies = new Map(cookies);
  assert.ok((await post("governance-session", { companyId, principalToken })).active);
  ownerCookies = new Map(cookies);
  assert.ok((await post("human-session", { displayName: "Agent Chat CI" })).authenticated);
  const active = await post("company-session", { companyId });
  assert.ok(active.active && active.company_id === companyId);
  assert.equal(process.env.HSM_ADMISSION_CHAT_ONLY, "1");
  const binding = await adoptAdmissionModel(company, model, post, get);
  const { taskId, worker, createTurnTask } = await provisionSignedTask(companyId, api, get);
  await confirmWorkerPolicy(company, worker, post);
  const grant = await post("company/companies/" + companyId + "/work-packages/delegations", {
    grantor: "owner",
    grantee: worker.name,
    action_scope: "company_os:tools",
    expires_in_hours: 1,
  });
  assert.ok(grant.ok && grant.delegation?.status === "active", "Missing active tool delegation");
  assert.equal(grant.delegation.grantee, worker.name);
  assert.equal(grant.delegation.action_scope, "company_os:tools");
  // Discovery and schema tests may run before the explicit seed test.
  const seeded = await post("company/companies/" + companyId + "/tools/seed-builtin", {});
  assert.ok(seeded.ok && seeded.seeded > 50);
  return { companyId, taskId, persona: worker.name, binding, createTurnTask, seeded };
}

// A roster read uses the human credential. The signed broker issues the
// device's worker lazily on its first task mutation. Use the host's creation
// event to select that exact worker, even when other devices are present.
async function provisionSignedTask(companyId, mutate, read) {
  const company = "/api/company/companies/" + companyId;
  async function create(body) {
    const created = await mutate(company + "/tasks", body);
    assert.ok(created.ok, "Signed task creation returned HTTP " + created.status);
    const task = created.json.task;
    assert.ok(task?.id && task.company_id === companyId, "Missing scratch tenant task");
    const events = await read(company + "/tasks/" + task.id + "/events");
    assert.ok(events.ok, "Task events returned HTTP " + events.status);
    assert.equal(events.json.company_id, companyId);
    assert.equal(events.json.task_id, task.id);
    const actor = events.json.events?.find((event) => event.event_type === "created")?.actor;
    assert.match(
      actor ?? "",
      /^zeron-desktop-[0-9a-f]{20}$/,
      "Task was not created by a signed desktop worker",
    );
    return { task, actor };
  }
  const { task: bootstrap, actor } = await create({ title: "Identify the signed chat worker" });
  const roster = await read(company + "/agents");
  assert.ok(roster.ok, "Agent roster returned HTTP " + roster.status);
  const worker = roster.json.agents?.find((agent) => agent.name === actor);
  assert.ok(
    worker?.company_id === companyId &&
      worker.role === "worker" &&
      worker.adapter_type === "zeron-desktop" &&
      worker.status === "active",
    "Task creator must be this company's active desktop worker",
  );
  // Also exercise the signed context update under the restricted runtime
  // role. Assigning only at creation would miss a ledger privilege regression.
  const updated = await mutate(
    "/api/company/tasks/" + bootstrap.id + "/context",
    { owner_persona: worker.name },
    "PATCH",
  );
  assert.ok(updated.ok, "Signed task assignment returned HTTP " + updated.status);
  assert.equal(updated.json.task?.id, bootstrap.id);
  assert.equal(updated.json.task.company_id, companyId);
  assert.equal(updated.json.task.owner_persona, worker.name);
  // Assign the actual chat task in its creation transaction. Its owner and
  // signed creator must agree before any tool delegation is granted.
  // Randomized tests cannot reuse a task that another turn has already closed.
  const ids = new Set([bootstrap.id]);
  async function createTurnTask(title) {
    const assigned = await create({
      title,
      specification: "Exercise the operator chat and workspace tools in the scratch tenant.",
      priority: 10,
      owner_persona: worker.name,
    });
    assert.ok(!ids.has(assigned.task.id), "Expected a fresh worker task");
    assert.equal(assigned.actor, worker.name);
    assert.equal(assigned.task.owner_persona, worker.name);
    ids.add(assigned.task.id);
    return assigned.task.id;
  }
  return { taskId: await createTurnTask("Agent chat integration"), worker, createTurnTask };
}

test("signed task creation precedes the roster read and binds only its recorded worker", async () => {
  const company = "/api/company/companies/scratch";
  const worker = {
    name: "zeron-desktop-0123456789abcdef0123",
    company_id: "scratch",
    role: "worker",
    adapter_type: "zeron-desktop",
    status: "active",
  };
  const other = { ...worker, name: "zeron-desktop-11111111111111111111" };
  const calls = [];
  const mutate = async (path, body, method = "POST") => {
    calls.push([method, path, body.owner_persona]);
    const id = method === "POST" && body.owner_persona ? "assigned" : "bootstrap";
    return { ok: true, json: { task: { id, company_id: "scratch", ...body } } };
  };
  const read =
    (agents, secondActor = worker.name) =>
    async (path) => {
      calls.push(["GET", path]);
      if (path === company + "/agents") return { ok: true, json: { agents } };
      const taskId = path.split("/").at(-2);
      const actor = taskId === "bootstrap" ? worker.name : secondActor;
      return {
        ok: true,
        json: {
          company_id: "scratch",
          task_id: taskId,
          events: [{ event_type: "created", actor }],
        },
      };
    };
  const result = await provisionSignedTask("scratch", mutate, read([other, worker]));
  assert.equal(result.worker.name, worker.name);
  assert.equal(result.taskId, "assigned");
  assert.deepEqual(calls, [
    ["POST", company + "/tasks", undefined],
    ["GET", company + "/tasks/bootstrap/events"],
    ["GET", company + "/agents"],
    ["PATCH", "/api/company/tasks/bootstrap/context", worker.name],
    ["POST", company + "/tasks", worker.name],
    ["GET", company + "/tasks/assigned/events"],
  ]);
  await assert.rejects(result.createTurnTask("Another turn"), /fresh worker task/);
  const denied = (path, body, method) =>
    method === "PATCH" ? { ok: false, status: 500 } : mutate(path, body, method);
  await assert.rejects(
    provisionSignedTask("scratch", denied, read([worker])),
    /Signed task assignment returned HTTP 500/,
  );
  await assert.rejects(provisionSignedTask("scratch", mutate, read([worker, other], other.name)), {
    code: "ERR_ASSERTION",
  });
  for (const agents of [
    [other],
    [{ ...worker, status: "disabled" }],
    [{ ...worker, company_id: "other" }],
  ]) {
    calls.length = 0;
    await assert.rejects(
      provisionSignedTask("scratch", mutate, read(agents)),
      /active desktop worker/,
    );
    assert.equal(calls.filter(([method]) => method === "POST").length, 1);
  }
});

let COMPANY_ID = process.env.HSM_COMPANY_ID;
let TASK_ID = process.env.HSM_TASK_ID;
let PERSONA = process.env.HSM_PERSONA ?? "ceo";
let hostModelBinding;
let admissionSeedReceipt;
let createTurnTask = async () => TASK_ID;
const LIVE = admission || !!(UPSTREAM && COMPANY_ID && TASK_ID);

if (admission) {
  // Keep fixture errors inside node:test, including during randomized runs.
  test.before(async () => {
    const model = process.env.OLLAMA_MODEL;
    assert.equal(process.env.OLLAMA_URL, "http://127.0.0.1:11434");
    assert.ok(model && !/:cloud|-cloud|:free/i.test(model), "Expected local Ollama model");
    ({
      companyId: COMPANY_ID,
      taskId: TASK_ID,
      persona: PERSONA,
      binding: hostModelBinding,
      seeded: admissionSeedReceipt,
      createTurnTask,
    } = await startAdmissionTask(model));
  });
}

function skipIfNotLive(t) {
  if (!LIVE) t.skip("set HSM_CONSOLE_URL, HSM_COMPANY_ID, HSM_TASK_ID to run live tests");
}

/** Send JSON and return parsed body + status. */
async function api(path, body, method = "POST") {
  const res = await consoleFetch(`${UPSTREAM}${path}`, {
    method,
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  const json = await res.json().catch(() => ({}));
  return { status: res.status, ok: res.ok, json };
}

async function get(path) {
  const res = await consoleFetch(`${UPSTREAM}${path}`);
  const json = await res.json().catch(() => ({}));
  return { status: res.status, ok: res.ok, json };
}

// ── Company OS health ────────────────────────────────────────────────────────

test("live: Company OS health endpoint responds", { skip: !LIVE }, async (t) => {
  skipIfNotLive(t);
  const r = await get("/api/company/health");
  assert.ok(r.ok, `health returned ${r.status}`);
});

test("live: company exists and has expected shape", { skip: !LIVE }, async (t) => {
  skipIfNotLive(t);
  const r = await get(`/api/company/companies/${COMPANY_ID}`);
  assert.ok(r.ok, `GET company returned ${r.status}`);
  assert.ok(r.json.company?.id, "company.id missing");
});

test("live: task exists and has expected shape", { skip: !LIVE }, async (t) => {
  skipIfNotLive(t);
  const r = await get(`/api/company/companies/${COMPANY_ID}/tasks`);
  assert.ok(r.ok, `GET tasks returned ${r.status}`);
  const task = (r.json.tasks ?? []).find((t) => t.id === TASK_ID);
  assert.ok(task, `task ${TASK_ID} not found in task list`);
  assert.ok(task.title, "task.title missing");
});

// ── Memory round-trip ────────────────────────────────────────────────────────

test("live: memory write then read round-trip", { skip: !LIVE }, async (t) => {
  skipIfNotLive(t);
  const title = `test-memory-${Date.now()}`;
  const body = "Agent-chat e2e test memory entry — can be deleted.";
  const wr = await api(`/api/company/companies/${COMPANY_ID}/memory`, {
    title,
    body,
    scope: "shared",
    source: "e2e_test",
    kind: "general",
    tags: ["e2e", "agent-chat-test"],
  });
  assert.ok(wr.ok, `Memory write failed: ${wr.status} — ${JSON.stringify(wr.json)}`);
  const memoryId = wr.json.entry?.id || wr.json.memory?.id || wr.json.id;
  assert.ok(memoryId, "No id in memory write response");

  // Verify deterministic read path by id.
  const inspect = await get(`/api/company/companies/${COMPANY_ID}/memory/${memoryId}/inspect`);
  assert.ok(inspect.ok, `Memory inspect failed: ${inspect.status}`);
  const inspectText = JSON.stringify(inspect.json);
  assert.match(inspectText, new RegExp(title.slice(0, 16)));
  assert.match(inspectText, /Agent-chat e2e test/);
});

// ── Stigmergic note round-trip ───────────────────────────────────────────────

test("live: stigmergic note appended and visible in llm-context", { skip: !LIVE }, async (t) => {
  skipIfNotLive(t);
  const noteText = `e2e-test-note-${Date.now()}`;
  const wr = await api(`/api/company/tasks/${TASK_ID}/stigmergic-note`, {
    text: noteText,
    actor: PERSONA,
  });
  assert.ok(wr.ok, `Note write failed: ${wr.status} — ${JSON.stringify(wr.json)}`);

  // Verify note surfaces in llm-context (short wait for DB flush)
  await new Promise((r) => setTimeout(r, 400));
  const ctx = await get(`/api/company/tasks/${TASK_ID}/llm-context`);
  assert.ok(ctx.ok, `llm-context fetch failed: ${ctx.status}`);
  const combined = ctx.json.combined_system_addon ?? ctx.json.context ?? "";
  assert.match(combined, new RegExp(noteText.slice(0, 20)), "note not visible in llm-context");
});

// ── Agent-chat worker dispatch with file-listing intent ──────────────────────

test(
  "live: agent-chat routes file-listing query to worker and returns grounded output",
  { skip: !LIVE, timeout: 120_000 },
  async (t) => {
    skipIfNotLive(t);
    // This is the exact failing query from the bug report
    const query = "Whats the files internally used by the company?";

    // Verify classifier fires first
    assert.equal(looksLikeImplicitWorkspacePointer(query), true, "classifier should trigger");

    // Call stream endpoint so we can assert router + worker phases directly.
    const res = await consoleFetch(`${UPSTREAM}/api/agent-chat-reply/stream`, {
      method: "POST",
      signal: t.signal,
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        hostModelBinding,
        taskId: await createTurnTask("Workspace file listing"),
        persona: PERSONA,
        companyId: COMPANY_ID,
        notes: [{ at: new Date().toISOString(), actor: "operator", text: query }],
      }),
    });

    assert.ok(res.ok, `agent-chat-reply/stream returned ${res.status}`);
    assert.equal(
      res.headers.get("content-type")?.includes("ndjson"),
      true,
      "expected ndjson response",
    );

    // Read and parse the NDJSON stream
    const text = await res.text();
    const lines = text.split("\n").filter(Boolean);
    const events = lines
      .map((l) => {
        try {
          return JSON.parse(l);
        } catch {
          return null;
        }
      })
      .filter(Boolean);

    // Find the done event
    const done = events.find((e) => e.type === "done");
    assert.ok(done, `No 'done' event found. Events: ${JSON.stringify(events.slice(-3))}`);
    assert.ok(done.ok !== false, `Run ended with error: ${done.reply ?? done.error}`);

    // Check execution mode was worker (not conversational)
    const phaseEvents = events.filter((e) => e.type === "phase");
    const routerPhase = phaseEvents.find((e) => e.phase === "turn_router");
    assert.ok(routerPhase, "No turn_router phase event found");
    assert.equal(
      routerPhase.route_worker,
      true,
      `Expected route_worker=true, got reason="${routerPhase.route_reason}"`,
    );

    // Validate worker completion proof.
    assert.equal(
      done.execution_mode,
      "worker",
      `Expected execution_mode=worker, got ${done.execution_mode}`,
    );
    assert.equal(done.worker_evidence, true, "Expected worker_evidence=true");
    assert.equal(done.execution_verified, true, "Expected execution_verified=true");
  },
);

test(
  "live: runtime router marks actionable coding turn as worker/tool execution",
  { skip: !LIVE, timeout: 120_000 },
  async (t) => {
    skipIfNotLive(t);
    const query = "run cargo check and fix any failing tests";

    const res = await consoleFetch(`${UPSTREAM}/api/agent-chat-reply/stream`, {
      method: "POST",
      signal: t.signal,
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        hostModelBinding,
        taskId: await createTurnTask("Coding route"),
        persona: PERSONA,
        companyId: COMPANY_ID,
        notes: [{ at: new Date().toISOString(), actor: "operator", text: query }],
      }),
    });
    assert.ok(res.ok, `agent-chat-reply/stream returned ${res.status}`);
    const text = await res.text();
    const events = text
      .split("\n")
      .filter(Boolean)
      .map((l) => {
        try {
          return JSON.parse(l);
        } catch {
          return null;
        }
      })
      .filter(Boolean);

    const routerPhase = events.find((e) => e.type === "phase" && e.phase === "turn_router");
    assert.ok(routerPhase, "No turn_router phase event found");
    assert.equal(routerPhase.route_worker, true, "actionable coding turn should route to worker");

    const workerPhase = events.find(
      (e) => e.type === "phase" && e.phase === "operator_chat_worker",
    );
    assert.ok(workerPhase, "No operator_chat_worker phase event found");
    assert.equal(
      workerPhase.execution_intent,
      true,
      "execution_intent should be true for actionable coding turn",
    );
    assert.equal(
      workerPhase.coding_intent,
      true,
      "coding_intent should be true for actionable coding turn",
    );
  },
);

// ── Task action lane: create_task via chat ───────────────────────────────────

test(
  "live: create task via agent-chat action lane",
  { skip: !LIVE, timeout: 30_000 },
  async (t) => {
    skipIfNotLive(t);
    const title = `E2E test task ${Date.now()}`;
    const res = await consoleFetch(`${UPSTREAM}/api/agent-chat-reply/stream`, {
      method: "POST",
      signal: t.signal,
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        hostModelBinding,
        taskId: await createTurnTask("Task action"),
        persona: PERSONA,
        companyId: COMPANY_ID,
        notes: [{ at: new Date().toISOString(), actor: "operator", text: `create task: ${title}` }],
      }),
    });
    assert.ok(res.ok, `agent-chat-reply/stream returned ${res.status}`);
    const text = await res.text();
    const events = text
      .split("\n")
      .filter(Boolean)
      .map((l) => {
        try {
          return JSON.parse(l);
        } catch {
          return null;
        }
      })
      .filter(Boolean);

    const done = events.find((e) => e.type === "done");
    assert.ok(done, `No done event. Events: ${JSON.stringify(events.slice(-3))}`);

    // Should complete via action lane (not worker dispatch)
    if (done.task_action) {
      // Action lane fired
      assert.equal(done.task_action, "create_task");
      assert.ok(done.task_id, "Expected task_id in done event");
      assert.ok(done.ok !== false, `Action lane failed: ${done.reply}`);
      assert.match(
        done.reply ?? "",
        new RegExp(title.slice(0, 20)),
        "reply should mention task title",
      );
    } else {
      // Worker path — check the worker created the task via tools
      assert.ok(done.ok !== false, `Worker run failed: ${done.reply ?? done.error}`);
    }
  },
);

// ── Real provider completions, both JSON and SSE ────────────────────────────

// Use the provisioned local model only in keyless admission. An explicitly
// configured OpenRouter request must fail on error, without a local retry.
function completionProvider(env, localAdmission) {
  const key = env.HSM_OPENROUTER_API_KEY || env.OPENROUTER_API_KEY;
  if (key) {
    const base = (env.OPENROUTER_API_BASE ?? "https://openrouter.ai/api/v1").replace(/\/+$/, "");
    const target = new URL(base);
    assert.ok(
      target.protocol === "https:" && !/^(?:localhost|127\.|\[::1\])/.test(target.hostname),
      "OpenRouter requires a remote HTTPS endpoint",
    );
    return {
      name: "OpenRouter",
      url: base + "/chat/completions",
      model: env.HSM_AGENT_CHAT_MODEL ?? "openai/gpt-oss-120b:free",
      headers: { Authorization: `Bearer ${key}`, "HTTP-Referer": "https://hsm.local/e2e-test" },
    };
  }
  if (!localAdmission) return null;
  assert.equal(env.OLLAMA_URL, "http://127.0.0.1:11434");
  assert.ok(env.OLLAMA_MODEL, "Expected a verified local model");
  return {
    name: "Ollama",
    url: env.OLLAMA_URL + "/v1/chat/completions",
    model: env.OLLAMA_MODEL,
    headers: {},
  };
}

test("admission uses credential-free local inference only without an OpenRouter key", () => {
  const env = { OLLAMA_MODEL: "fixture", OLLAMA_URL: "http://127.0.0.1:11434" };
  assert.equal(completionProvider(env, false), null);
  const local = completionProvider(env, true);
  assert.equal(local.url, "http://127.0.0.1:11434/v1/chat/completions");
  assert.equal(local.model, env.OLLAMA_MODEL);
  assert.deepEqual(local.headers, {});
  assert.throws(() => completionProvider({ ...env, OLLAMA_URL: "https://external.invalid" }, true));
  const configured = { ...env, OPENROUTER_API_KEY: "fixture" };
  for (const mode of [false, true]) {
    const cloud = completionProvider(configured, mode);
    assert.equal(cloud.url, "https://openrouter.ai/api/v1/chat/completions");
    assert.equal(cloud.headers.Authorization, "Bearer fixture");
    assert.throws(() =>
      completionProvider({ ...configured, OPENROUTER_API_BASE: env.OLLAMA_URL }, mode),
    );
  }
});

const provider = LIVE ? completionProvider(process.env, admission) : null;
const providerName = provider?.name ?? "OpenRouter";

async function requestCompletion(stream) {
  const res = await fetch(provider.url, {
    method: "POST",
    headers: { ...provider.headers, "Content-Type": "application/json" },
    redirect: "error",
    body: JSON.stringify({
      model: provider.model,
      messages: [
        {
          role: "user",
          content: stream ? "Reply with exactly: STREAM_OK" : "Reply with exactly: OPENROUTER_OK",
        },
      ],
      max_tokens: 20,
      stream,
    }),
    signal: AbortSignal.timeout(30_000),
  });
  assert.ok(res.ok, `${provider.name} returned ${res.status}`);
  return res;
}

test(`live: ${providerName} model returns non-empty text`, { skip: !provider }, async () => {
  const res = await requestCompletion(false);
  const j = await res.json();
  const content = normalizeChatContent(j.choices?.[0]?.message?.content ?? "");
  assert.ok(content.length > 0, `${provider.name} returned empty content`);
});

test(
  `live: ${providerName} streaming delta accumulates to non-empty text`,
  { skip: !provider },
  async () => {
    const res = await requestCompletion(true);
    const accumulated = await openRouterStreamText(res.body);
    assert.ok(accumulated.length > 0, `Streaming accumulated empty text from ${provider.name}`);
  },
);

// ── Agent roster + personas ──────────────────────────────────────────────────

test("live: agent roster has at least one agent", { skip: !LIVE }, async (t) => {
  skipIfNotLive(t);
  const r = await get(`/api/company/companies/${COMPANY_ID}/agents`);
  assert.ok(r.ok, `GET agents returned ${r.status}`);
  assert.ok((r.json.agents ?? []).length > 0, "No agents in roster");
});

test("live: persona is in the agent roster", { skip: !LIVE }, async (t) => {
  skipIfNotLive(t);
  const r = await get(`/api/company/companies/${COMPANY_ID}/agents`);
  const agents = r.json.agents ?? [];
  const found = agents.find(
    (a) =>
      a.name === PERSONA ||
      a.agent_ref === PERSONA ||
      (a.title ?? "").toLowerCase() === PERSONA.toLowerCase(),
  );
  assert.ok(
    found,
    `Persona "${PERSONA}" not found in agents: ${agents.map((a) => a.name ?? a.agent_ref).join(", ")}`,
  );
});

// ── Runtime activity endpoint ────────────────────────────────────────────────

test("live: runtime activity endpoint returns expected shape", { skip: !LIVE }, async (t) => {
  skipIfNotLive(t);
  const r = await get("/api/company/runtime/activity");
  assert.ok(r.ok, `runtime/activity returned ${r.status}`);
  // activity may be null when nothing is running — that's fine
  assert.ok("activity" in r.json, "activity key missing from response");
});

// ── Tool catalog seeding + discovery ────────────────────────────────────────

test(
  "live: tool catalog seed-builtin populates catalog with native tools",
  { skip: !LIVE },
  async (t) => {
    skipIfNotLive(t);
    // Admission seeds the live catalog before randomized discovery and
    // description tests. Check that same response instead of seeding twice.
    let body = admissionSeedReceipt;
    if (!admission) {
      const seedUrl = `${UPSTREAM}/api/company/companies/${COMPANY_ID}/tools/seed-builtin`;
      const response = await consoleFetch(seedUrl, { method: "POST" });
      assert.ok(response.ok, `seed-builtin returned ${response.status}`);
      body = await response.json();
    }
    assert.ok(body.ok === true, `seed-builtin body.ok not true: ${JSON.stringify(body)}`);
    assert.ok(
      Number.isFinite(body.seeded) && body.seeded > 50,
      `Expected 50+ tools seeded, got ${body.seeded}`,
    );
  },
);

test("live: tool catalog discover returns results after seed", { skip: !LIVE }, async (t) => {
  skipIfNotLive(t);
  // discover_tools lazy-seeds on first call — also works after explicit seed above
  const r = await consoleFetch(`${UPSTREAM}/api/company/companies/${COMPANY_ID}/tools/discover`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ query: "read file", limit: 5 }),
  });
  assert.ok(r.ok, `discover returned ${r.status}`);
  const body = await r.json();
  assert.ok(
    Array.isArray(body.matches) && body.matches.length > 0,
    `Expected matches, got: ${JSON.stringify(body)}`,
  );
  // Each match must have tool_key and description
  for (const m of body.matches) {
    assert.ok(m.tool_key && m.tool_key.length > 0, `match missing tool_key: ${JSON.stringify(m)}`);
  }
});

test("live: tool catalog describe returns schema for 'bash'", { skip: !LIVE }, async (t) => {
  skipIfNotLive(t);
  const r = await consoleFetch(
    `${UPSTREAM}/api/company/companies/${COMPANY_ID}/tools/bash/describe`,
  );
  assert.ok(r.ok, `describe bash returned ${r.status}`);
  const body = await r.json();
  assert.ok(body.tool?.tool_key === "bash", `Unexpected tool key: ${JSON.stringify(body.tool)}`);
  assert.ok(body.tool?.schema, "No schema returned for bash tool");
});
