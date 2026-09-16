import test from "node:test";
import assert from "node:assert/strict";

import {
  buildExecutionEvidenceReply,
  isTerminalAgentChatStatus,
  isWorkerDispatchRoutingStubText,
  isCompanionPlanningNarration,
  shouldSkipAgentChatNotePoll,
  shouldSuppressAgentChatToolEvent,
  shouldExposeRuntimePayload,
  operatorFacingAgentChatFailure,
} from "../app/lib/agent-chat-stream-policy.mjs";

test("runtime stream hides orchestration/internal events", () => {
  assert.equal(
    shouldExposeRuntimePayload({
      event_type: "tool_start",
      tool_name: "worker_dispatch",
      message: "worker dispatch started",
    }),
    false,
  );
});

test("runtime stream exposes harness lifecycle like claude-harness CompletionEvent", () => {
  assert.equal(
    shouldExposeRuntimePayload({
      event_type: "state_transition",
      harness_state: "running",
      message: "queued -> running",
    }),
    true,
  );
  assert.equal(
    shouldExposeRuntimePayload({
      event_type: "loop_iteration",
      message: "iter 2",
    }),
    true,
  );
});

test("runtime stream exposes tool_start_delta for non-internal tools (Rust worker parity)", () => {
  assert.equal(
    shouldExposeRuntimePayload({
      event_type: "tool_start_delta",
      tool_name: "bash",
      message: "partial argv",
    }),
    true,
  );
});

test("runtime stream keeps IDE and skill/Hermes tool events", () => {
  assert.equal(
    shouldExposeRuntimePayload({
      event_type: "tool_start",
      tool_name: "bash",
      message: "executing command",
    }),
    true,
  );
  assert.equal(
    shouldExposeRuntimePayload({
      event_type: "tool_complete",
      tool_name: "read",
      message: "read complete",
    }),
    true,
  );
  assert.equal(
    shouldExposeRuntimePayload({
      event_type: "tool_start",
      tool_name: "repo_intel",
      message: "skill dispatch",
    }),
    true,
  );
});

test("runtime stream accepts canonical and legacy tool completion aliases", () => {
  for (const event_type of ["tool_complete", "tool_completion", "tool_end"]) {
    assert.equal(
      shouldExposeRuntimePayload({
        event_type,
        tool_name: "company_list_tasks",
        message: "done",
      }),
      true,
    );
  }
});

test("client stream policy suppresses only noisy dispatch/tool scaffolding", () => {
  assert.equal(
    isWorkerDispatchRoutingStubText("Routed this turn through the worker agent loop; run id abc"),
    true,
  );
  assert.equal(isWorkerDispatchRoutingStubText("Here is the actual answer from tools."), false);

  assert.equal(shouldSuppressAgentChatToolEvent({ tool_name: "worker_dispatch", message: "worker dispatch started" }), true);
  assert.equal(shouldSuppressAgentChatToolEvent({ event_type: "tool_start_delta", tool_name: "read", message: "partial" }), true);
  assert.equal(shouldSuppressAgentChatToolEvent({ event_type: "tool_start", tool_name: "bash", message: "tool started" }), true);
  assert.equal(shouldSuppressAgentChatToolEvent({ event_type: "tool_error", tool_name: "bash", success: false, message: "failed" }), false);
  assert.equal(shouldSuppressAgentChatToolEvent({ event_type: "tool_complete", tool_name: "read", message: "read Cargo.toml" }), false);
});

test("Outlook app-routing failures never expose Computer Use documentation", () => {
  const leaked = [
    "Invalid app: Microsoft Outlook",
    "",
    "## Computer Use",
    "Control native apps and browsers on the user's computer.",
    "### API",
    "```typescript",
    "interface Target {}",
    "```",
  ].join("\n");

  const rendered = operatorFacingAgentChatFailure(leaked);

  assert.equal(
    rendered,
    "The Outlook desktop app is not the Company OS email connector. I’ll use the managed Outlook Mail account; connect Microsoft in Company OS if no mailbox is listed.",
  );
  assert.doesNotMatch(rendered, /Computer Use|interface Target|Invalid app/i);
  assert.equal(operatorFacingAgentChatFailure("Stripe key not configured"), "Stripe key not configured");
});

test("client stream policy does not wait for a second note after terminal done", () => {
  assert.equal(isTerminalAgentChatStatus("success"), true);
  assert.equal(isTerminalAgentChatStatus("error"), true);
  assert.equal(isTerminalAgentChatStatus("running"), false);
  assert.equal(shouldSkipAgentChatNotePoll({ finalized: true, status: "running" }), true);
  assert.equal(shouldSkipAgentChatNotePoll({ finalized: false, status: "success" }), true);
  assert.equal(shouldSkipAgentChatNotePoll({ finalized: false, status: "running" }), false);
});

test("completion outcomes keep pending handoff distinct from verified completion", () => {
  const pending = {
    ok: true,
    outcome: "worker_handoff_pending",
    status: "running",
    finalized: false,
    execution_verified: false,
    run_id: "run-1",
  };
  const verified = {
    ok: true,
    outcome: "verified_worker_completion",
    status: "success",
    finalized: true,
    execution_verified: true,
    run_id: "run-2",
  };
  const rejected = {
    ok: false,
    outcome: "worker_rejected_unverified",
    status: "error",
    finalized: true,
    execution_verified: false,
    run_id: "run-3",
  };

  assert.equal(shouldSkipAgentChatNotePoll(pending), false);
  assert.equal(shouldSkipAgentChatNotePoll(verified), true);
  assert.equal(verified.execution_verified, true);
  assert.equal(pending.execution_verified, false);
  assert.equal(rejected.ok, false);
});

test("execution completion reply is concise with proof and not companion planning chatter", () => {
  const planning =
    "Got it—starting the day’s work. I’ll begin by inspecting the repository layout and then run grep.";
  assert.equal(isCompanionPlanningNarration(planning), true);

  const reply = buildExecutionEvidenceReply({
    summary: "cargo check passed",
    executionVerified: true,
    artifacts: {
      touched_files: [
        { path: "src/a.rs", tools: ["read", "edit"] },
        { path: "src/b.rs", tools: ["write"] },
      ],
    },
  });
  assert.match(reply, /cargo check passed/);
  assert.match(reply, /Evidence: 2 files touched/);
  assert.match(reply, /tools: edit, read, write/);
  assert.doesNotMatch(reply.toLowerCase(), /inspect(ing)? the repository layout/);
});

test("execution completion reply strips worker log noise and reasoning preamble", () => {
  const noisy = [
    "worker start actor=ceo skill=operator-chat",
    "worker error: insufficient retrieval evidence",
    "worker reply: We need to know what user wants. Might be ask next.",
    "Here is the cleaned answer from tools.",
    "",
    "---",
    "*Agentic tool loop: 2 tool calls (read, list_directory) in 9.4s*",
  ].join("\n");
  const reply = buildExecutionEvidenceReply({
    summary: noisy,
    executionVerified: true,
    artifacts: { touched_files: [{ path: "Cargo.toml", tools: ["read"] }] },
  });
  assert.match(reply, /Here is the cleaned answer from tools\./);
  assert.doesNotMatch(reply, /We need to know what user wants/i);
  assert.doesNotMatch(reply, /worker error:/i);
  assert.doesNotMatch(reply, /Agentic tool loop:/i);
});

test("execution completion reply preserves long listing output", () => {
  const lines = Array.from({ length: 700 }, (_, i) => `[F] file-${String(i).padStart(4, "0")}.txt`).join("\n");
  const marker = "END_OF_FULL_LIST_MARKER";
  const reply = buildExecutionEvidenceReply({
    summary: `${lines}\n${marker}`,
    executionVerified: true,
    artifacts: { touched_files: [{ path: ".", tools: ["list_directory"] }] },
  });
  assert.match(reply, /END_OF_FULL_LIST_MARKER/);
});
