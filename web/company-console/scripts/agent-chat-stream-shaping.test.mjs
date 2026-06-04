import test from "node:test";
import assert from "node:assert/strict";

import {
  buildExecutionEvidenceReply,
  isCompanionPlanningNarration,
  shouldExposeRuntimePayload,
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
