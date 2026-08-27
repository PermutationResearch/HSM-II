import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

import {
  createAgentChatSessionController,
} from "../app/lib/use-agent-chat-session-controller.ts";

const ROOT = resolve(import.meta.dirname, "..");

function controllerPorts(events, persisted) {
  return {
    requestRefinement: async () => events.push("refine"),
    evictTask: () => events.push("evict"),
    persistNotes: (_persona, _taskId, notes) => persisted.push(notes),
    startPollingForReply: () => events.push("poll"),
    consumeStreamEffect: () => events.push("effect"),
    getStreamedText: () => "",
    getLiveToolEvents: () => [],
    resetStreamText: () => events.push("reset-stream"),
    flushStreamText: () => events.push("flush-stream"),
    beginTurn: () => events.push("begin-turn"),
    beginStream: () => events.push("begin-stream"),
    taskReady: () => events.push("task-ready"),
    resetTurnArtifacts: () => events.push("reset-artifacts"),
    clearLiveToolEvents: () => events.push("clear-tools"),
    setSending: (value) => events.push(`sending:${value}`),
    setThinking: (value) => events.push(`thinking:${value}`),
    setError: (message) => events.push(`error:${message ?? ""}`),
    setTypeoutNote: (note) => events.push(`typeout:${note?.text ?? ""}`),
    setInvite: () => events.push("invite"),
    setRun: () => events.push("run"),
    mergeFetchedRun: () => events.push("merge-run"),
    refreshWorkspace: async () => { events.push("refresh"); },
    invalidateThread: () => events.push("invalidate"),
  };
}

function selection(overrides = {}) {
  return {
    apiBase: "http://company-os.test",
    companyId: "company-1",
    persona: "Maya",
    draft: "Inspect the task",
    taskId: "task-1",
    title: "Builder",
    role: "Engineer",
    registryId: "agent-1",
    invalidateOperatorThread: true,
    ...overrides,
  };
}

test("session controller rejects empty input before any transport work", async () => {
  const events = [];
  const persisted = [];
  const controller = createAgentChatSessionController(
    selection({ draft: "  " }),
    controllerPorts(events, persisted),
    async () => assert.fail("stream reader must not run"),
  );

  await controller.sendHandoff();

  assert.deepEqual(events, ["error:Message required."]);
  assert.deepEqual(persisted, []);
});

test("session controller owns note persistence, stream settlement, and refresh", async () => {
  const originalFetch = globalThis.fetch;
  const requests = [];
  const events = [];
  const persisted = [];
  globalThis.fetch = async (input) => {
    const url = String(input);
    requests.push(url);
    if (url.endsWith("/models/active")) {
      return Response.json({ active_model: "openai/gpt-test" });
    }
    if (url.endsWith("/stigmergic-note")) {
      return Response.json({
        context_notes: [{ at: "2026-08-26T00:00:00Z", actor: "operator", text: "Inspect the task" }],
      });
    }
    if (url.includes("/api/agent-chat-reply/stream")) {
      return new Response("stream\n", { status: 200 });
    }
    throw new Error(`unexpected request: ${url}`);
  };

  try {
    const controller = createAgentChatSessionController(
      selection(),
      controllerPorts(events, persisted),
      async () => ({
        reply: {
          ok: true,
          reply: "Inspection complete.",
          at: "2026-08-26T00:00:01Z",
        },
        hadStreamedText: false,
      }),
    );

    await controller.sendHandoff();
  } finally {
    globalThis.fetch = originalFetch;
  }

  assert.equal(requests.length, 3);
  assert.match(requests[0], /models\/active$/);
  assert.match(requests[1], /tasks\/task-1\/stigmergic-note$/);
  assert.match(requests[2], /agent-chat-reply\/stream$/);
  assert.equal(persisted.length, 2);
  assert.equal(persisted[1].at(-1).text, "Inspection complete.");
  assert.deepEqual(events, [
    "begin-turn",
    "task-ready",
    "begin-stream",
    "flush-stream",
    "thinking:false",
    "reset-stream",
    "typeout:Inspection complete.",
    "thinking:false",
    "refresh",
    "reset-artifacts",
    "clear-tools",
    "invalidate",
    "sending:false",
  ]);
});

test("right rail delegates the turn lifecycle and keeps NDJSON reduction pure", () => {
  const rail = readFileSync(resolve(ROOT, "app/components/console/WorkspaceRightRail.tsx"), "utf8");
  const controller = readFileSync(resolve(ROOT, "app/lib/use-agent-chat-session-controller.ts"), "utf8");
  const reducer = readFileSync(resolve(ROOT, "app/lib/agent-chat-client-stream.ts"), "utf8");

  assert.match(rail, /useAgentChatSessionController/);
  assert.doesNotMatch(rail, /const sendHandoff = useCallback\(async/);
  assert.match(controller, /persistOperatorTurn/);
  assert.match(controller, /openTurnStream/);
  assert.match(controller, /settleReply/);
  assert.match(controller, /createAgentChatSessionController/);
  assert.match(reducer, /reduceAgentChatNdjsonChunk/);
  assert.doesNotMatch(reducer, /\bfetch\b|useState|useEffect|useCallback/);

  for (const moduleName of [
    "WorkspaceAgentTranscript",
    "WorkspaceAgentRunPanel",
    "DocumentSourcesNotebook",
    "WorkspaceAgentChatComposer",
  ]) {
    assert.match(rail, new RegExp(moduleName), `right rail must delegate to ${moduleName}`);
  }
});
