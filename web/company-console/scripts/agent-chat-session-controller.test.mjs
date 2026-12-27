import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

import {
  AGENT_CHAT_TURN_IN_FLIGHT_MESSAGE,
  AGENT_CHAT_TURN_STOPPED_MESSAGE,
  createAgentChatSessionController,
} from "../app/lib/use-agent-chat-session-controller.ts";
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

test("a task committed before a lost response is recovered by its label after reload", async (t) => {
  const items = new Map();
  const previous = Object.getOwnPropertyDescriptor(globalThis, "sessionStorage");
  Object.defineProperty(globalThis, "sessionStorage", {
    configurable: true,
    value: {
      getItem: (key) => items.get(key) ?? null,
      setItem: (key, value) => items.set(key, value),
      removeItem: (key) => items.delete(key),
    },
  });
  t.after(() => {
    if (previous) Object.defineProperty(globalThis, "sessionStorage", previous);
    else delete globalThis.sessionStorage;
  });
  const tasks = [];
  const calls = [];
  let createKey;
  let turn;
  t.mock.method(globalThis, "fetch", async (input, init) => {
    const url = String(input);
    if (url.endsWith("/models/active")) return Response.json(adopted);
    if (url.endsWith("/tasks") && init.method === "POST") {
      createKey = new Headers(init.headers).get("Idempotency-Key");
      tasks.push({ ...JSON.parse(init.body), company_id: "company-1", id: "committed" });
      calls.push("create");
      throw new TypeError("Lost response");
    }
    if (url.includes("/tasks?")) {
      calls.push("lookup");
      return Response.json({ tasks, next_offset: null });
    }
    if (url.includes("/agent-chat-reply/stream")) {
      turn = JSON.parse(init.body);
      calls.push("turn");
      return new Response("ok");
    }
    throw new Error(url);
  });
  const send = () =>
    createAgentChatSessionController(
      selection({ taskId: null }),
      controllerPorts([], []),
      async () => ({
        reply: { ok: true, reply: "Done" },
        hadStreamedText: false,
      }),
    ).sendHandoff();
  await send();
  await send();
  assert.deepEqual(calls, ["create", "lookup", "turn"]);
  assert.ok(createKey);
  assert.equal(turn.taskId, "committed");
  assert.equal(items.size, 0);
});

test("a failed task lookup blocks resubmission and a confirmed miss reuses the key", async (t) => {
  const attempts = [];
  let lookups = 0;
  t.mock.method(globalThis, "fetch", async (input, init) => {
    const url = String(input);
    if (url.endsWith("/models/active")) return Response.json(adopted);
    if (url.endsWith("/tasks") && init.method === "POST") {
      attempts.push(new Headers(init.headers).get("Idempotency-Key"));
      throw new TypeError("Failed to fetch");
    }
    if (url.includes("/tasks?")) {
      if (++lookups === 1) return new Response(null, { status: 503 });
      return Response.json({ tasks: [], next_offset: null });
    }
    throw new Error(url);
  });
  const controller = createAgentChatSessionController(
    selection({ taskId: null }),
    controllerPorts([], []),
  );
  await controller.sendHandoff();
  await controller.sendHandoff();
  assert.equal(attempts.length, 1);
  await controller.sendHandoff();
  assert.ok(attempts[0]);
  assert.deepEqual(attempts, [attempts[0], attempts[0]]);
});

test("a lost turn acknowledgment is checked before retry, and new sends get new keys", async (t) => {
  const keys = [];
  const accepted = new Set();
  const checks = [];
  const events = [];
  t.mock.method(globalThis, "fetch", async (input, init) => {
    const url = String(input);
    if (url.endsWith("/models/active")) return Response.json(adopted);
    if (url.endsWith("/tasks/task-1")) return Response.json({ task: { id: "task-1" } });
    const key = new Headers(init.headers).get("Idempotency-Key");
    if (init.method === "GET") {
      checks.push(key);
      return Response.json({ claimed: accepted.has(key) });
    }
    keys.push(key);
    if (keys.length > 1) accepted.add(key);
    throw new TypeError("Failed to fetch");
  });
  const controller = createAgentChatSessionController(selection(), controllerPorts(events, []));
  assert.equal(await controller.sendHandoff(), "retryable");
  assert.equal(await controller.sendHandoff(), "accepted");
  assert.equal(await controller.sendHandoff(), "accepted");
  assert.ok(keys[0]);
  assert.equal(keys[0], keys[1]);
  assert.notEqual(keys[1], keys[2]);
  assert.deepEqual(checks, keys);
});

test("an unknown turn can be reconciled after the lookup service recovers without a second send", async (t) => {
  let sends = 0;
  let checks = 0;
  t.mock.method(globalThis, "fetch", async (input, init) => {
    const url = String(input);
    if (url.endsWith("/models/active")) return Response.json(adopted);
    if (url.endsWith("/tasks/task-1")) return Response.json({ task: { id: "task-1" } });
    if (init.method === "GET") {
      if (++checks === 1) return new Response(null, { status: 503 });
      return Response.json({ claimed: true });
    }
    sends++;
    throw new TypeError("Lost acknowledgment");
  });
  const controller = createAgentChatSessionController(selection(), controllerPorts([], []));
  assert.equal(await controller.sendHandoff(), "unknown");
  assert.equal(await controller.sendHandoff(), "accepted");
  assert.equal(sends, 1);
});

test("an expired claim cannot turn a delivery check into another billed turn", async (t) => {
  t.mock.timers.enable({ apis: ["Date"], now: 10_000 });
  let sends = 0;
  t.mock.method(globalThis, "fetch", async (input, init) => {
    const url = String(input);
    if (url.endsWith("/models/active")) return Response.json(adopted);
    if (url.endsWith("/tasks/task-1")) return Response.json({ task: { id: "task-1" } });
    if (init.method === "GET") return Response.json({ claimed: false });
    sends++;
    return new Response(null, { status: 502 });
  });
  const controller = createAgentChatSessionController(selection(), controllerPorts([], []));
  assert.equal(await controller.sendHandoff(), "unknown");
  t.mock.timers.tick(11 * 60_000);
  assert.equal(await controller.sendHandoff(), "unknown");
  assert.equal(sends, 1);
});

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
