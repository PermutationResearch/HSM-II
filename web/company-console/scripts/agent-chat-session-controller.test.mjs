import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

import {
  AGENT_CHAT_TURN_IN_FLIGHT_MESSAGE,
  AGENT_CHAT_TURN_STOPPED_MESSAGE,
  createAgentChatSessionController,
} from "../app/lib/use-agent-chat-session-controller.ts";
import { nextAgentReplyIndex } from "../app/lib/agent-chat-typeout.ts";
import { readAgentChatStream } from "../app/lib/use-agent-chat-stream-controller.ts";

const ROOT = resolve(import.meta.dirname, "..");

const adopted = {
  active_model: "openai/gpt-test",
  host_model_binding: {
    schema: "hsm.company_os.host_model_binding.v1",
    provider: "vllm",
    model: "openai/gpt-test",
    effective_model: "openai/gpt-test",
    source: "company_adopted_fallback",
    attestation: { authority: "company_os", reference: "company_active_model:openai/gpt-test" },
    fallback_policy: "company_adopted",
    fallback_reason: "model served on the company cluster",
    requested_model: null,
  },
};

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
    refreshWorkspace: async () => {
      events.push("refresh");
    },
    invalidateThread: () => events.push("invalidate"),
  };
}

/** One-shot latch: `wait` resolves the first time `open` is called. */
function latch() {
  let open;
  const wait = new Promise((resolve) => {
    open = resolve;
  });
  return { wait, open };
}

/** Fake transport for a turn whose stream body is handed to the test as `chunks`. */
function installTurnFetch(requests, bodyFactory) {
  const originalFetch = globalThis.fetch;
  globalThis.fetch = async (input, init) => {
    const url = String(input);
    requests.push(url);
    if (url.endsWith("/models/active")) {
      return Response.json(adopted);
    }
    if (url.endsWith("/companies/company-1/tasks/task-1")) {
      return Response.json({ task: { id: "task-1", company_id: "company-1" } });
    }
    if (url.includes("/api/agent-chat-reply/stream")) {
      if (init?.signal?.aborted) throw new DOMException("The operation was aborted.", "AbortError");
      return new Response(bodyFactory(), { status: 200 });
    }
    throw new Error(`unexpected request: ${url}`);
  };
  return () => {
    globalThis.fetch = originalFetch;
  };
}

function textDeltaLine(text) {
  return `${JSON.stringify({
    type: "stream_event",
    event: { type: "content_block_delta", delta: { type: "text_delta", text } },
  })}\n`;
}

function selection(overrides = {}) {
  return {
    apiBase: "http://company-os.test",
    companyId: "company-1",
    persona: "Maya",
    draft: "Inspect the task",
    notes: [],
    taskId: "task-1",
    title: "Builder",
    role: "Engineer",
    registryId: "agent-1",
    skillSelectionMode: "recommend",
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
  let sentBinding;
  globalThis.fetch = async (input, init) => {
    const url = String(input);
    requests.push(url);
    if (url.endsWith("/models/active")) {
      return Response.json(adopted);
    }
    if (url.endsWith("/companies/company-1/tasks/task-1")) {
      return Response.json({ task: { id: "task-1", company_id: "company-1" } });
    }
    if (url.includes("/api/agent-chat-reply/stream")) {
      sentBinding = JSON.parse(init.body).host_model_binding;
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
  assert.deepEqual(sentBinding, adopted.host_model_binding);
  assert.match(requests[0], /models\/active$/);
  assert.match(
    requests[1],
    /companies\/company-1\/tasks\/task-1$/,
    "an existing task is verified, not re-noted",
  );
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

test("completed replies keep the short cadence and reach the end within 60 ticks", () => {
  assert.equal(nextAgentReplyIndex("", 0), 0);
  assert.equal(nextAgentReplyIndex("abcde", 0), 4);
  assert.equal(nextAgentReplyIndex("abcde", 4), 5);
  assert.equal(nextAgentReplyIndex("abcde", 5), 5);
  for (const length of [240, 241, 4000, 8000]) {
    const text = "x".repeat(length);
    let index = 0;
    for (let tick = 0; tick < 60 && index < length; tick++) {
      const next = nextAgentReplyIndex(text, index);
      assert.ok(next > index && next <= length);
      index = next;
    }
    assert.equal(index, length);
  }
});

test("a typeout tick never leaves half an emoji on screen", () => {
  const text = "abc🚀def";
  assert.equal(nextAgentReplyIndex(text, 0), 5);
  assert.equal(nextAgentReplyIndex(text, 5), text.length);
});

test("right rail delegates the turn lifecycle and keeps NDJSON reduction pure", () => {
  const rail = readFileSync(resolve(ROOT, "app/components/console/WorkspaceRightRail.tsx"), "utf8");
  const controller = readFileSync(
    resolve(ROOT, "app/lib/use-agent-chat-session-controller.ts"),
    "utf8",
  );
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

test("session controller refuses a second send while a turn is in flight", async () => {
  const requests = [];
  const events = [];
  const persisted = [];
  const readerEntered = latch();
  const streamRelease = latch();
  const restoreFetch = installTurnFetch(requests, () => "stream\n");
  const inFlight = { current: null };
  const ports = controllerPorts(events, persisted);
  let firstOutcome;
  try {
    const first = createAgentChatSessionController(
      selection({ draft: "First message" }),
      ports,
      async () => {
        readerEntered.open();
        await streamRelease.wait;
        return {
          reply: { ok: true, reply: "First reply.", at: "2026-09-16T00:00:01Z" },
          hadStreamedText: false,
          aborted: false,
        };
      },
      inFlight,
    );
    firstOutcome = first.sendHandoff();
    await Promise.race([
      readerEntered.wait,
      firstOutcome.then(() => assert.fail("turn finished before opening its stream")),
    ]);
    assert.equal(requests.length, 3, "first turn opened its stream");

    // Same session slot, a fresh draft: this is what a second Enter/Send mid-stream does.
    const second = createAgentChatSessionController(
      selection({ draft: "Second message" }),
      ports,
      async () => ({
        reply: { ok: true, reply: "Second reply." },
        hadStreamedText: false,
        aborted: false,
      }),
      inFlight,
    );
    assert.equal(await second.sendHandoff(), "refused");
    assert.equal(requests.length, 3, "refused send made no transport calls");
    assert.equal(persisted.length, 1, "refused send persisted nothing");
    assert.equal(
      events.filter((event) => event === "begin-turn").length,
      1,
      "refused send did not begin a turn",
    );
    assert.equal(events.at(-1), `error:${AGENT_CHAT_TURN_IN_FLIGHT_MESSAGE}`);

    streamRelease.open();
    assert.equal(await firstOutcome, "completed");
    assert.equal(events.at(-1), "sending:false");

    // Once the first turn settles the slot is free again.
    assert.equal(await second.sendHandoff(), "completed");
    assert.equal(requests.length, 6);
  } finally {
    streamRelease.open();
    await firstOutcome;
    restoreFetch();
  }
});

test("stop aborts the in-flight stream and settles the partial transcript once", async () => {
  const requests = [];
  const events = [];
  const persisted = [];
  const firstDelta = latch();
  let streamed = "";
  let bodyController;
  const body = new ReadableStream({
    start(controller) {
      bodyController = controller;
    },
  });
  let bodySent = false;
  const restoreFetch = installTurnFetch(requests, () => {
    if (bodySent) return "stream\n";
    bodySent = true;
    return body;
  });
  const inFlight = { current: null };
  const ports = {
    ...controllerPorts(events, persisted),
    consumeStreamEffect: (effect) => {
      if (effect.kind === "stream_event" && effect.textEffect?.append) {
        streamed += effect.textEffect.append;
        firstDelta.open();
      }
    },
    getStreamedText: () => streamed,
  };
  const controller = createAgentChatSessionController(
    selection(),
    ports,
    readAgentChatStream,
    inFlight,
  );
  let outcome;
  try {
    assert.equal(controller.stopHandoff(), false, "nothing to stop before a send");

    outcome = controller.sendHandoff();
    bodyController.enqueue(new TextEncoder().encode(textDeltaLine("Partial ")));
    bodyController.enqueue(new TextEncoder().encode(textDeltaLine("answer")));
    await Promise.race([
      firstDelta.wait,
      outcome.then(() => assert.fail("turn finished before delivering its first delta")),
    ]);
    // Let the second delta drain before stopping so the kept note holds both fragments.
    await new Promise((resolve) => setTimeout(resolve, 10));

    assert.equal(controller.stopHandoff(), true);
    assert.equal(await outcome, "stopped");
    assert.equal(controller.stopHandoff(), false, "a settled turn cannot be stopped twice");

    const settled = events.slice(events.indexOf("begin-stream") + 1);
    assert.deepEqual(settled, [
      "flush-stream",
      "typeout:",
      "reset-stream",
      "thinking:false",
      "reset-artifacts",
      "clear-tools",
      `error:${AGENT_CHAT_TURN_STOPPED_MESSAGE}`,
      "sending:false",
    ]);
    assert.equal(
      events.filter((event) => event === "poll").length,
      0,
      "no reply poll after a stop",
    );
    assert.equal(persisted.length, 2, "operator note, then the kept partial reply");
    const keptNotes = persisted[1].filter((note) => note.actor === "Maya");
    assert.deepEqual(
      keptNotes.map((note) => note.text),
      ["Partial answer"],
    );
    assert.equal(inFlight.current, null, "slot is released after the stop settles");

    // The session accepts the next send: the stop released the slot.
    const next = createAgentChatSessionController(
      selection({ draft: "Again" }),
      ports,
      async () => ({
        reply: { ok: true, reply: "Done.", at: "2026-09-16T00:00:02Z" },
        hadStreamedText: false,
        aborted: false,
      }),
      inFlight,
    );
    assert.equal(await next.sendHandoff(), "completed");
  } finally {
    controller.stopHandoff();
    await outcome;
    restoreFetch();
  }
});

test("a stopped turn ignores late stream effects, including after the next turn starts", async () => {
  const events = [];
  const persisted = [];
  const entered = latch();
  const release = latch();
  const restoreFetch = installTurnFetch([], () => "stream\n");
  const ports = controllerPorts(events, persisted);
  const inFlight = { current: null };
  let emitLate;
  let outcome;
  try {
    const controller = createAgentChatSessionController(
      selection(),
      ports,
      async (_body, consume) => {
        emitLate = () => consume({ kind: "thin_harness", model: "late" });
        consume({ kind: "thin_harness", model: "current" });
        entered.open();
        await release.wait;
        emitLate();
        return { reply: { ok: true, reply: "Late reply" }, hadStreamedText: false, aborted: false };
      },
      inFlight,
    );
    outcome = controller.sendHandoff();
    await Promise.race([entered.wait, outcome.then(() => assert.fail("stream never opened"))]);
    assert.equal(controller.stopHandoff(), true);
    assert.equal(controller.stopHandoff(), false);
    release.open();
    assert.equal(await outcome, "stopped");
    assert.equal(
      events.filter((event) => event === "effect").length,
      1,
      "only pre-stop effects reach the UI",
    );
    const next = createAgentChatSessionController(
      selection(),
      ports,
      async () => {
        emitLate();
        return { reply: { ok: true, reply: "New reply" }, hadStreamedText: false, aborted: false };
      },
      inFlight,
    );
    assert.equal(await next.sendHandoff(), "completed");
    assert.equal(
      events.filter((event) => event === "effect").length,
      1,
      "old callbacks cannot affect a new turn",
    );
    assert.equal(persisted.at(-1).at(-1).text, "New reply");
  } finally {
    release.open();
    await outcome;
    restoreFetch();
  }
});

test("a delayed run lookup cannot overwrite a subsequent turn", async () => {
  const events = [];
  const persisted = [];
  const release = latch();
  const lookedUp = latch();
  const restoreFetch = installTurnFetch([], () => "stream\n");
  const transport = globalThis.fetch;
  const delivered = latch();
  globalThis.fetch = async (input, init) => {
    if (String(input).endsWith("/agent-runs/old-run")) {
      lookedUp.open();
      await release.wait;
      const response = Response.json({ run: { id: "old-run", status: "completed" } });
      const json = response.json.bind(response);
      response.json = async () => {
        const body = await json();
        delivered.open();
        return body;
      };
      return response;
    }
    return transport(input, init);
  };
  try {
    const slot = { current: null };
    const ports = controllerPorts(events, persisted);
    const first = createAgentChatSessionController(
      selection(),
      ports,
      async () => ({
        reply: { ok: true, run_id: "old-run", reply: "First" },
        hadStreamedText: false,
      }),
      slot,
    );
    assert.equal(await first.sendHandoff(), "completed");
    await lookedUp.wait;
    const next = createAgentChatSessionController(
      selection(),
      ports,
      async () => ({
        reply: { ok: true, reply: "Second" },
        hadStreamedText: false,
      }),
      slot,
    );
    assert.equal(await next.sendHandoff(), "completed");
    release.open();
    await delivered.wait;
    // Drain the lookup's promise continuations, without a wall-clock sleep.
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal(events.includes("merge-run"), false, "old run lookup must not reach the new turn");
    assert.equal(persisted.at(-1).at(-1).text, "Second");
  } finally {
    release.open();
    restoreFetch();
  }
});

test("stream reader returns the partial state instead of throwing when its signal aborts", async () => {
  let bodyController;
  const body = new ReadableStream({
    start(controller) {
      bodyController = controller;
    },
  });
  const abort = new AbortController();
  const effects = [];
  const result = readAgentChatStream(body, (effect) => effects.push(effect), abort.signal);
  try {
    bodyController.enqueue(new TextEncoder().encode(textDeltaLine("hello")));
    await new Promise((resolve) => setTimeout(resolve, 5));
    abort.abort();
    const settled = await result;
    assert.equal(settled.aborted, true);
    assert.equal(settled.hadStreamedText, true);
    assert.equal(settled.reply.ok, false, "no done event arrived before the abort");
    assert.equal(effects.length, 1);
    assert.equal(effects[0].textEffect.append, "hello");
  } finally {
    abort.abort();
    await result;
  }
});
