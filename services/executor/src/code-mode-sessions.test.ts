import assert from "node:assert/strict";
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { CodeModeHost } from "./code-mode-host.js";
import { CodeModeSessionRegistry } from "./code-mode-sessions.js";
import { ExecutionEvidenceStore } from "./execution-evidence.js";
import { routeRequiresExecutorControl } from "./executor-control.js";
import { KernelJudgeClient, PinnedKernelJudgeAdapter } from "./kernel-judge.js";

const EXPECTED_KERNEL_MECHANISM = process.platform === "linux" ? "landlock-seccomp" : "seatbelt";

function workspace(): string {
  return mkdtempSync(join(tmpdir(), "code-mode-session-"));
}

async function create(registry: CodeModeSessionRegistry, root: string): Promise<string> {
  const created = await registry.create(root);
  assert.deepEqual(created.sandbox, {
    mechanism: EXPECTED_KERNEL_MECHANISM,
    profile: "code-mode",
    enforced: true,
  });
  assert.equal(created.evidenceBoundary, "per_cell");
  return created.sessionId;
}

interface Frame {
  type: string;
  [key: string]: unknown;
}

/** Polls `next` past `pending` results until a real frame or EOF arrives. */
async function frame(registry: CodeModeSessionRegistry, id: string): Promise<Frame | "eof"> {
  for (let attempt = 0; attempt < 40; attempt += 1) {
    const outcome = await registry.next(id, 500);
    if (outcome.eof) return "eof";
    if (outcome.line) return outcome.line as Frame;
  }
  throw new Error("no frame within the poll budget");
}

async function completed(
  registry: CodeModeSessionRegistry,
  id: string,
): Promise<Awaited<ReturnType<CodeModeSessionRegistry["next"]>>> {
  for (let attempt = 0; attempt < 40; attempt += 1) {
    const outcome = await registry.next(id, 500);
    if (outcome.pending) continue;
    return outcome;
  }
  throw new Error("no completion within the poll budget");
}

test("a session drives a real cell to completion over the registry", async () => {
  const root = workspace();
  const evidence = new ExecutionEvidenceStore();
  const registry = new CodeModeSessionRegistry(evidence);
  const id = await create(registry, root);
  try {
    registry.send(id, {
      type: "execute",
      cell_id: 1,
      source: 'text("from the sandbox");',
      tools: [],
      stored: {},
    });
    assert.equal(evidence.isActive(`code-mode:${id}:1`), true);
    const outcome = await completed(registry, id);
    assert.equal((outcome.line as Frame).type, "done");
    assert.deepEqual((outcome.line as Frame).content, [
      { type: "input_text", text: "from the sandbox" },
    ]);
    // The per-cell durable evidence carries the session's kernel-sandbox
    // attestation (bead nk0 item 3): an audit of the finished record — not just
    // the live create() response — shows how the worker was confined.
    assert.deepEqual(outcome.evidence, {
      executionId: `code-mode:${id}:1`,
      status: "finished",
      toolResultCount: 0,
      sandbox: { mechanism: EXPECTED_KERNEL_MECHANISM, profile: "code-mode", enforced: true },
    });
    assert.equal(evidence.isActive(`code-mode:${id}:1`), false);
  } finally {
    await registry.terminate(id);
    rmSync(root, { recursive: true, force: true });
  }
});

test("Linux session creation fails closed before state or evidence when confirmation is missing", async () => {
  const root = workspace();
  const launcherRoot = mkdtempSync(join(tmpdir(), "code-mode-unconfirmed-launcher-"));
  const launcher = join(launcherRoot, "hsm-executor-linux-sandbox");
  writeFileSync(launcher, "#!/bin/sh\nexit 0\n", { mode: 0o700 });
  chmodSync(launcher, 0o700);
  const previousLauncher = process.env.HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER;
  process.env.HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER = launcher;
  const evidence = new ExecutionEvidenceStore();
  let evidenceBegins = 0;
  const beginEvidence = evidence.begin.bind(evidence);
  evidence.begin = (...args) => {
    evidenceBegins += 1;
    return beginEvidence(...args);
  };
  const registry = new CodeModeSessionRegistry(
    evidence,
    (workspaceRoot) => new CodeModeHost({ workspaceRoot, platform: "linux" }),
  );
  try {
    await assert.rejects(
      () => registry.create(root),
      /before (?:sandbox )?confirmation|before attestation confirmation/,
    );
    assert.equal(registry.size(), 0, "an unconfirmed launcher must not create a session");
    assert.equal(evidenceBegins, 0, "an unconfirmed launcher must not create evidence");
  } finally {
    if (previousLauncher === undefined) delete process.env.HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER;
    else process.env.HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER = previousLauncher;
    rmSync(launcherRoot, { recursive: true, force: true });
    rmSync(root, { recursive: true, force: true });
  }
});

test("execute source is validated before a cell evidence scope or host write", async () => {
  const root = workspace();
  const evidence = new ExecutionEvidenceStore();
  const registry = new CodeModeSessionRegistry(evidence);
  const id = await create(registry, root);
  try {
    assert.throws(
      () =>
        registry.send(id, {
          type: "execute",
          cell_id: 1,
          source: 'await fetch("https://example.com");',
          tools: [],
          stored: {},
        }),
      /sandbox policy rejected code/,
    );
    assert.equal(evidence.isActive(`code-mode:${id}:1`), false);

    // A rejected source must not poison or occupy the session.
    registry.send(id, {
      type: "execute",
      cell_id: 1,
      source: 'text("validated");',
      tools: [],
      stored: {},
    });
    const outcome = await completed(registry, id);
    assert.equal((outcome.line as Frame).type, "done");
  } finally {
    await registry.terminate(id);
    rmSync(root, { recursive: true, force: true });
  }
});

test("the former arguments[10] require escape has no module or network authority", async () => {
  const root = workspace();
  const registry = new CodeModeSessionRegistry();
  const id = await create(registry, root);
  try {
    registry.send(id, {
      type: "execute",
      cell_id: 1,
      source: `const r = arguments[10];
               const recovered = text.constructor("return globalThis.process")();
               text(typeof recovered);
               const net = r("node:net"); text(net);`,
      tools: [],
      stored: {},
    });
    const outcome = await completed(registry, id);
    assert.equal((outcome.line as Frame).type, "error");
    assert.deepEqual((outcome.line as Frame).content, []);
    assert.match(
      String((outcome.line as Frame).message),
      /arguments is not defined|constructor|Code generation from strings disallowed/,
    );
  } finally {
    await registry.terminate(id);
    rmSync(root, { recursive: true, force: true });
  }
});

test("termination confirms child close before aborting active evidence", async () => {
  const root = workspace();
  const evidence = new ExecutionEvidenceStore();
  const registry = new CodeModeSessionRegistry(evidence);
  const id = await create(registry, root);
  try {
    assert.throws(
      () => registry.send(id, { type: "tool_result", cell_id: 1, id: 1 }),
      /active-cell tool_result/,
    );
    registry.send(id, {
      type: "execute",
      cell_id: 1,
      source: 'await tools.read({path: "f"});',
      tools: [],
      stored: {},
    });
    assert.equal(evidence.isActive(`code-mode:${id}:1`), true);
    assert.equal(await registry.terminate(id), true);
    assert.equal(evidence.isActive(`code-mode:${id}:1`), false);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("unconfirmed termination retains the session and active evidence", async () => {
  const root = workspace();
  const evidence = new ExecutionEvidenceStore();
  const host = {
    sandboxAttestation: {},
    ready: async () => ({}),
    sendLine: () => {},
    nextLine: async () => null,
    terminate: async () => false,
  } as unknown as CodeModeHost;
  const registry = new CodeModeSessionRegistry(evidence, () => host);
  const id = (await registry.create(root)).sessionId;
  try {
    registry.send(id, {
      type: "execute",
      cell_id: 1,
      source: 'await tools.read({path: "f"});',
      tools: [],
      stored: {},
    });
    assert.equal(evidence.isActive(`code-mode:${id}:1`), true);
    assert.equal(await registry.terminate(id), false);
    assert.equal(registry.size(), 1, "unconfirmed host must remain reconcilable");
    assert.equal(evidence.isActive(`code-mode:${id}:1`), true);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a protocol read survives a pending poll and delivers the late frame exactly once", async () => {
  const root = workspace();
  let resolveRead!: (line: Buffer) => void;
  const delayedRead = new Promise<Buffer>((resolve) => {
    resolveRead = resolve;
  });
  const host = {
    sandboxAttestation: {
      mechanism: EXPECTED_KERNEL_MECHANISM,
      profile: "code-mode",
      enforced: true,
    },
    ready: async () => ({
      mechanism: EXPECTED_KERNEL_MECHANISM,
      profile: "code-mode",
      enforced: true,
    }),
    sendLine: () => {},
    nextLine: () => delayedRead,
    terminate: async () => true,
  } as unknown as CodeModeHost;
  const registry = new CodeModeSessionRegistry(new ExecutionEvidenceStore(), () => host);
  const id = await create(registry, root);
  try {
    registry.send(id, {
      type: "execute",
      cell_id: 1,
      source: 'text("late");',
      tools: [],
      stored: {},
    });
    assert.deepEqual(await registry.next(id, 1), { pending: true });
    resolveRead(Buffer.from('{"type":"done","cell_id":1,"content":[]}'));
    // Let the host read settle completely before the next HTTP poll. The
    // session must retain the resolved frame, not merely the in-flight promise.
    await new Promise((resolve) => setImmediate(resolve));
    const outcome = await registry.next(id, 100);
    assert.equal((outcome.line as Frame).type, "done");
  } finally {
    await registry.terminate(id);
    rmSync(root, { recursive: true, force: true });
  }
});

test("a terminal error frame records a failed cell instead of successful evidence", async () => {
  const root = workspace();
  const evidence = new ExecutionEvidenceStore();
  const host = {
    sandboxAttestation: {
      mechanism: EXPECTED_KERNEL_MECHANISM,
      profile: "code-mode",
      enforced: true,
    },
    ready: async () => ({
      mechanism: EXPECTED_KERNEL_MECHANISM,
      profile: "code-mode",
      enforced: true,
    }),
    sendLine: () => {},
    nextLine: async () => Buffer.from('{"type":"error","cell_id":1,"message":"boom"}'),
    terminate: async () => true,
  } as unknown as CodeModeHost;
  const registry = new CodeModeSessionRegistry(evidence, () => host);
  const id = await create(registry, root);
  try {
    registry.send(id, {
      type: "execute",
      cell_id: 1,
      source: 'throw new Error("boom")',
      tools: [],
      stored: {},
    });
    const outcome = await registry.next(id, 100);
    assert.equal((outcome.line as Frame).type, "error");
    const retained = evidence.get(`code-mode:${id}:1`);
    assert.deepEqual(retained?.outcome, { status: "failed" });
    assert.equal(retained?.cleanup, "not_required");
  } finally {
    await registry.terminate(id);
    rmSync(root, { recursive: true, force: true });
  }
});

test("EOF is judged as an advisory stop but retains the active cell as unresolved evidence", async () => {
  const root = workspace();
  const evidence = new ExecutionEvidenceStore();
  const host = {
    sandboxAttestation: {
      mechanism: EXPECTED_KERNEL_MECHANISM,
      profile: "code-mode",
      enforced: true,
    },
    ready: async () => ({
      mechanism: EXPECTED_KERNEL_MECHANISM,
      profile: "code-mode",
      enforced: true,
    }),
    sendLine: () => {},
    nextLine: async () => null,
    terminate: async () => true,
  } as unknown as CodeModeHost;
  const registry = new CodeModeSessionRegistry(
    evidence,
    () => host,
    new KernelJudgeClient([new PinnedKernelJudgeAdapter()]),
  );
  const id = await create(registry, root);
  try {
    registry.send(id, {
      type: "execute",
      cell_id: 1,
      source: "await new Promise(() => {})",
      tools: [],
      stored: {},
    });
    const outcome = await registry.next(id, 100);
    assert.equal(outcome.eof, true);
    assert.equal(outcome.stop?.judge.choice, "unexpected_stop");
    assert.equal(outcome.stop?.judge.provider, "pinned");
    assert.equal(outcome.stop?.recoveryRoute, "reconciliation_required");
    assert.equal(evidence.isActive(`code-mode:${id}:1`), false);
    const retained = evidence.get(`code-mode:${id}:1`);
    assert.deepEqual(retained?.outcome, { status: "unknown" });
    assert.equal(retained?.cleanup, "unconfirmed");
    assert.equal(retained?.judgeReceipts?.[0]?.choice, "unexpected_stop");
  } finally {
    await registry.terminate(id);
    rmSync(root, { recursive: true, force: true });
  }
});

test("a legacy boolean code-mode tool response is retained but cannot authorize continuation", async () => {
  const root = workspace();
  const evidence = new ExecutionEvidenceStore();
  const registry = new CodeModeSessionRegistry(evidence);
  const id = await create(registry, root);
  try {
    registry.send(id, {
      type: "execute",
      cell_id: 1,
      source: 'const r = await tools.read({path: "f"}); text(r.bytes);',
      tools: [],
      stored: {},
    });
    const call = (await frame(registry, id)) as Frame;
    assert.equal(call.type, "tool_call");
    assert.equal(call.name, "read");
    // This is the step the Rust driver performs: policy-gate, dispatch, answer.
    assert.throws(
      () =>
        registry.send(id, {
          type: "tool_result",
          cell_id: 1,
          id: call.id,
          value: { bytes: 7 },
          success: true,
        }),
      /legacy.*reconciliation required/,
    );
    await assert.rejects(registry.next(id, 1), /reconciliation required/);
    await registry.terminate(id);
    const retained = evidence.get(`code-mode:${id}:1`);
    assert.deepEqual(retained?.toolResults[0]?.outcome, {
      status: "legacy_unverified",
      reported_success: true,
    });
    assert.equal(retained?.toolResults[0]?.cleanup, "unspecified");
    assert.equal(retained?.outcome.status, "unknown");
  } finally {
    await registry.terminate(id);
    rmSync(root, { recursive: true, force: true });
  }
});

test("a typed code-mode tool result records exact evidence and continues the cell", async () => {
  const root = workspace();
  const evidence = new ExecutionEvidenceStore();
  const sent: unknown[] = [];
  const frames = [Buffer.from('{"type":"tool_call","cell_id":1,"id":7,"name":"read"}')];
  const host = {
    sandboxAttestation: {
      mechanism: EXPECTED_KERNEL_MECHANISM,
      profile: "code-mode",
      enforced: true,
    },
    ready: async () => ({
      mechanism: EXPECTED_KERNEL_MECHANISM,
      profile: "code-mode",
      enforced: true,
    }),
    sendLine: (message: unknown) => sent.push(message),
    nextLine: async () => frames.shift() ?? null,
    terminate: async () => true,
  } as unknown as CodeModeHost;
  const registry = new CodeModeSessionRegistry(evidence, () => host);
  const id = await create(registry, root);
  try {
    registry.send(id, {
      type: "execute",
      cell_id: 1,
      source: 'await tools.read({path: "f"})',
      tools: [],
      stored: {},
    });
    const call = await registry.next(id, 100);
    assert.equal((call.line as Frame).type, "tool_call");
    registry.send(id, {
      type: "tool_result",
      cell_id: 1,
      id: 7,
      value: { bytes: 7 },
      success: true,
      evidence_schema: "hsm.code_mode_tool_result.v2",
      outcome: { status: "succeeded" },
      cleanup: "not_required",
    });
    assert.equal(sent.length, 2, "typed result must reach the sandbox runtime");
    const outcome = await registry.next(id, 100);
    assert.equal(outcome.eof, true);
    assert.equal(outcome.stop?.judge.choice, "unexpected_stop");
    assert.equal(outcome.stop?.recoveryRoute, "reconciliation_required");
    const retained = evidence.get(`code-mode:${id}:1`);
    assert.deepEqual(retained?.toolResults[0]?.outcome, { status: "succeeded" });
    assert.equal(retained?.toolResults[0]?.cleanup, "not_required");
  } finally {
    await registry.terminate(id);
    rmSync(root, { recursive: true, force: true });
  }
});

test("a typed unknown code-mode tool result is retained and blocks continuation", async () => {
  const root = workspace();
  const evidence = new ExecutionEvidenceStore();
  const sent: unknown[] = [];
  const frames = [Buffer.from('{"type":"tool_call","cell_id":1,"id":7,"name":"read"}')];
  const host = {
    sandboxAttestation: {
      mechanism: EXPECTED_KERNEL_MECHANISM,
      profile: "code-mode",
      enforced: true,
    },
    ready: async () => ({
      mechanism: EXPECTED_KERNEL_MECHANISM,
      profile: "code-mode",
      enforced: true,
    }),
    sendLine: (message: unknown) => sent.push(message),
    nextLine: async () => frames.shift() ?? null,
    terminate: async () => true,
  } as unknown as CodeModeHost;
  const registry = new CodeModeSessionRegistry(evidence, () => host);
  const id = await create(registry, root);
  try {
    registry.send(id, {
      type: "execute",
      cell_id: 1,
      source: 'await tools.read({path: "f"})',
      tools: [],
      stored: {},
    });
    assert.equal(((await registry.next(id, 100)).line as Frame).type, "tool_call");
    assert.throws(
      () =>
        registry.send(id, {
          type: "tool_result",
          cell_id: 1,
          id: 7,
          value: "read transport ended after dispatch",
          success: false,
          evidence_schema: "hsm.code_mode_tool_result.v2",
          outcome: { status: "unknown" },
          cleanup: "unspecified",
        }),
      /reconciliation required/,
    );
    assert.equal(sent.length, 1, "unresolved evidence must not reach the sandbox runtime");
    await assert.rejects(registry.next(id, 1), /reconciliation required/);
    await registry.terminate(id);
    const retained = evidence.get(`code-mode:${id}:1`);
    assert.deepEqual(retained?.toolResults[0]?.outcome, { status: "unknown" });
    assert.equal(retained?.toolResults[0]?.cleanup, "unspecified");
  } finally {
    await registry.terminate(id);
    rmSync(root, { recursive: true, force: true });
  }
});

test("a quiet cell reports pending rather than holding the caller", async () => {
  const root = workspace();
  const registry = new CodeModeSessionRegistry();
  const id = await create(registry, root);
  try {
    const started = Date.now();
    const outcome = await registry.next(id, 200);
    assert.equal(outcome.pending, true);
    assert.ok(Date.now() - started < 5000, "pending must return promptly");
  } finally {
    await registry.terminate(id);
    rmSync(root, { recursive: true, force: true });
  }
});

test("terminate is idempotent and unknown sessions are rejected", async () => {
  const root = workspace();
  const registry = new CodeModeSessionRegistry();
  const id = await create(registry, root);
  try {
    assert.equal(registry.size(), 1);
    assert.equal(await registry.terminate(id), true);
    assert.equal(await registry.terminate(id), false, "terminate must be idempotent");
    assert.equal(registry.size(), 0);
    assert.throws(() => registry.send(id, { type: "execute" }), /unknown code-mode session/);
    await assert.rejects(() => registry.next(id, 100), /unknown code-mode session/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("idle sessions are reaped so hosts cannot leak", async () => {
  const root = workspace();
  const registry = new CodeModeSessionRegistry();
  await create(registry, root);
  try {
    assert.equal(await registry.sweepIdle(Date.now()), 0, "a fresh session survives");
    // Far past the idle budget.
    assert.equal(await registry.sweepIdle(Date.now() + 60 * 60 * 1000), 1);
    assert.equal(registry.size(), 0);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("code-mode session routes are control-authorized on every verb", () => {
  for (const [method, url] of [
    ["POST", "/code-mode/session"],
    ["POST", "/code-mode/session/abc/send"],
    ["GET", "/code-mode/session/abc/next?wait_ms=500"],
    ["DELETE", "/code-mode/session/abc"],
  ] as const) {
    assert.equal(
      routeRequiresExecutorControl(method, url),
      true,
      `${method} ${url} must require executor control`,
    );
  }
  // Unrelated routes keep their existing gating.
  assert.equal(routeRequiresExecutorControl("GET", "/health"), false);
});

function reviewHost(
  nextLine: () => Promise<Buffer | null>,
  terminate: () => Promise<boolean> = async () => true,
): CodeModeHost {
  return {
    ready: async () => ({
      mechanism: EXPECTED_KERNEL_MECHANISM,
      profile: "code-mode",
      enforced: true,
    }),
    sendLine: () => {},
    nextLine,
    terminate,
  } as unknown as CodeModeHost;
}

const reviewExecute = (cell_id: number) => ({
  type: "execute",
  cell_id,
  source: 'text("ok")',
  tools: [],
  stored: {},
});

test("review: concurrent polls never receive the same protocol frame", async () => {
  let resolve!: (value: Buffer) => void;
  const incoming = new Promise<Buffer>((done) => {
    resolve = done;
  });
  const registry = new CodeModeSessionRegistry(new ExecutionEvidenceStore(), () =>
    reviewHost(() => incoming),
  );
  const id = (await registry.create("/tmp")).sessionId;
  try {
    registry.send(id, reviewExecute(1));
    const first = registry.next(id, 1000);
    const second = registry.next(id, 1000);
    resolve(Buffer.from('{"type":"done","cell_id":1}'));
    const results = await Promise.allSettled([first, second]);
    assert.equal(
      results.filter(
        (result) => result.status === "fulfilled" && (result.value.line as Frame)?.type === "done",
      ).length,
      1,
    );
    assert.equal(results.filter((result) => result.status === "rejected").length, 1);
  } finally {
    await registry.terminate(id);
  }
});

test("review: completed cell identifiers cannot replace evidence", async () => {
  const evidence = new ExecutionEvidenceStore();
  const registry = new CodeModeSessionRegistry(evidence, () =>
    reviewHost(async () => Buffer.from('{"type":"done","cell_id":1}')),
  );
  const id = (await registry.create("/tmp")).sessionId;
  try {
    registry.send(id, reviewExecute(1));
    await registry.next(id, 100);
    assert.throws(() => registry.send(id, reviewExecute(1)), /cell id/);
    assert.equal(evidence.get(`code-mode:${id}:1`)?.outcome.status, "succeeded");
  } finally {
    await registry.terminate(id);
  }
});

test("review: malformed tool results poison an active session", async () => {
  const registry = new CodeModeSessionRegistry(new ExecutionEvidenceStore(), () =>
    reviewHost(async () => Buffer.from('{"type":"tool_call","cell_id":1,"id":1,"name":"read"}')),
  );
  const id = (await registry.create("/tmp")).sessionId;
  try {
    registry.send(id, reviewExecute(1));
    await registry.next(id, 100);
    assert.throws(
      () => registry.send(id, { type: "tool_result", cell_id: 1, id: 9, success: true }),
      /tool_result/,
    );
    await assert.rejects(registry.next(id, 10), /reconciliation|required|poisoned/);
  } finally {
    await registry.terminate(id);
  }
});

test("review: an unconfirmed protocol-failure cleanup cannot reuse the session", async () => {
  const registry = new CodeModeSessionRegistry(new ExecutionEvidenceStore(), () =>
    reviewHost(
      async () => Buffer.from("not json"),
      async () => false,
    ),
  );
  const id = (await registry.create("/tmp")).sessionId;
  registry.send(id, reviewExecute(1));
  await assert.rejects(registry.next(id, 100));
  assert.throws(() => registry.send(id, reviewExecute(2)), /poisoned|reconciliation/);
  assert.equal(registry.size(), 1, "unconfirmed host stays tracked for cleanup");
});

test("review: EOF closes the session before another cell can start", async () => {
  const registry = new CodeModeSessionRegistry(new ExecutionEvidenceStore(), () =>
    reviewHost(async () => null),
  );
  const id = (await registry.create("/tmp")).sessionId;
  registry.send(id, reviewExecute(1));
  assert.equal((await registry.next(id, 100)).eof, true);
  assert.throws(() => registry.send(id, reviewExecute(2)), /unknown|closed/);
});

test("review: failed explicit termination makes the session unusable", async () => {
  const registry = new CodeModeSessionRegistry(new ExecutionEvidenceStore(), () =>
    reviewHost(
      async () => null,
      async () => false,
    ),
  );
  const id = (await registry.create("/tmp")).sessionId;
  assert.equal(await registry.terminate(id), false);
  assert.throws(() => registry.send(id, reviewExecute(1)), /poisoned/);
});

test("review: readiness error is preserved and an unclosed host remains eligible for reaping", async () => {
  let attempts = 0;
  const host = reviewHost(
    async () => null,
    async () => {
      attempts += 1;
      if (attempts === 1) throw new Error("termination failed");
      return true;
    },
  );
  host.ready = async () => {
    throw new Error("readiness failed");
  };
  const registry = new CodeModeSessionRegistry(new ExecutionEvidenceStore(), () => host);
  await assert.rejects(registry.create("/tmp"), /readiness failed/);
  assert.equal(await registry.sweepIdle(), 1);
  assert.equal(attempts, 2);
});

test("review: negative tool identifiers are rejected as protocol failures", async () => {
  const registry = new CodeModeSessionRegistry(new ExecutionEvidenceStore(), () =>
    reviewHost(async () => Buffer.from('{"type":"tool_call","cell_id":1,"id":-1,"name":"read"}')),
  );
  const id = (await registry.create("/tmp")).sessionId;
  registry.send(id, reviewExecute(1));
  await assert.rejects(registry.next(id, 100), /tool_call/);
});

test("review: same-name calls retain their IDs when results arrive out of order", async () => {
  const frames = [
    Buffer.from('{"type":"tool_call","cell_id":1,"id":1,"name":"read"}'),
    Buffer.from('{"type":"tool_call","cell_id":1,"id":2,"name":"read"}'),
    Buffer.from('{"type":"done","cell_id":1}'),
  ];
  const evidence = new ExecutionEvidenceStore();
  const registry = new CodeModeSessionRegistry(evidence, () =>
    reviewHost(async () => frames.shift() ?? null),
  );
  const id = (await registry.create("/tmp")).sessionId;
  try {
    registry.send(id, reviewExecute(1));
    await registry.next(id, 100);
    await registry.next(id, 100);
    for (const call of [2, 1])
      registry.send(id, {
        type: "tool_result",
        cell_id: 1,
        id: call,
        success: true,
        evidence_schema: "hsm.code_mode_tool_result.v2",
        outcome: { status: "succeeded" },
        cleanup: "not_required",
      });
    await registry.next(id, 100);
    assert.deepEqual(
      evidence
        .get(`code-mode:${id}:1`)
        ?.toolResults.map((result) => (result as unknown as { callId: number }).callId),
      [2, 1],
    );
  } finally {
    await registry.terminate(id);
  }
});

test("review: in-flight session creation is included in the host capacity", async () => {
  let release!: () => void;
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  const registry = new CodeModeSessionRegistry(new ExecutionEvidenceStore(), () => {
    const host = reviewHost(async () => null);
    host.ready = async () => {
      await gate;
      return { mechanism: EXPECTED_KERNEL_MECHANISM, profile: "code-mode", enforced: true };
    };
    return host;
  });
  const creating = Array.from({ length: 32 }, () => registry.create("/tmp"));
  const overflow = registry.create("/tmp");
  try {
    await assert.rejects(
      Promise.race([
        overflow,
        new Promise<never>((_, reject) =>
          setImmediate(() => reject(new Error("admission was not bounded"))),
        ),
      ]),
      /code-mode session capacity exhausted/,
    );
  } finally {
    release();
    for (const result of await Promise.allSettled([...creating, overflow])) {
      if (result.status === "fulfilled") await registry.terminate(result.value.sessionId);
    }
  }
});

test("review: failed execute delivery poisons the session", async () => {
  const host = reviewHost(
    async () => null,
    async () => false,
  );
  host.sendLine = () => {
    throw new Error("stdin is closed");
  };
  const registry = new CodeModeSessionRegistry(new ExecutionEvidenceStore(), () => host);
  const id = (await registry.create("/tmp")).sessionId;
  assert.throws(() => registry.send(id, reviewExecute(1)), /stdin is closed/);
  assert.throws(() => registry.send(id, reviewExecute(2)), /poisoned/);
  assert.equal(await registry.terminate(id), false);
});

function reviewHost(nextLine: () => Promise<Buffer | null>, terminate: () => Promise<boolean> = async () => true): CodeModeHost {
  return {
    ready: async () => ({ mechanism: EXPECTED_KERNEL_MECHANISM, profile: 'code-mode', enforced: true }),
    sendLine: () => {}, nextLine, terminate,
  } as unknown as CodeModeHost;
}

const reviewExecute = (cell_id: number) => ({ type: 'execute', cell_id, source: 'text("ok")', tools: [], stored: {} });

test('review: concurrent polls never receive the same protocol frame', async () => {
  let resolve!: (value: Buffer) => void;
  const incoming = new Promise<Buffer>(done => { resolve = done; });
  const registry = new CodeModeSessionRegistry(new ExecutionEvidenceStore(), () => reviewHost(() => incoming));
  const id = (await registry.create('/tmp')).sessionId;
  try {
    registry.send(id, reviewExecute(1));
    const first = registry.next(id, 1000);
    const second = registry.next(id, 1000);
    resolve(Buffer.from('{"type":"done","cell_id":1}'));
    const results = await Promise.allSettled([first, second]);
    assert.equal(results.filter(result => result.status === 'fulfilled' && (result.value.line as Frame)?.type === 'done').length, 1);
    assert.equal(results.filter(result => result.status === 'rejected').length, 1);
  } finally { await registry.terminate(id); }
});

test('review: completed cell identifiers cannot replace evidence', async () => {
  const evidence = new ExecutionEvidenceStore();
  const registry = new CodeModeSessionRegistry(evidence, () => reviewHost(async () => Buffer.from('{"type":"done","cell_id":1}')));
  const id = (await registry.create('/tmp')).sessionId;
  try {
    registry.send(id, reviewExecute(1));
    await registry.next(id, 100);
    assert.throws(() => registry.send(id, reviewExecute(1)), /cell id/);
    assert.equal(evidence.get(`code-mode:${id}:1`)?.outcome.status, 'succeeded');
  } finally { await registry.terminate(id); }
});

test('review: malformed tool results poison an active session', async () => {
  const registry = new CodeModeSessionRegistry(new ExecutionEvidenceStore(), () => reviewHost(async () => Buffer.from('{"type":"tool_call","cell_id":1,"id":1,"name":"read"}')));
  const id = (await registry.create('/tmp')).sessionId;
  try {
    registry.send(id, reviewExecute(1));
    await registry.next(id, 100);
    assert.throws(() => registry.send(id, { type: 'tool_result', cell_id: 1, id: 9, success: true }), /tool_result/);
    await assert.rejects(registry.next(id, 10), /reconciliation|required|poisoned/);
  } finally { await registry.terminate(id); }
});

test('review: an unconfirmed protocol-failure cleanup cannot reuse the session', async () => {
  const registry = new CodeModeSessionRegistry(new ExecutionEvidenceStore(), () => reviewHost(async () => Buffer.from('not json'), async () => false));
  const id = (await registry.create('/tmp')).sessionId;
  registry.send(id, reviewExecute(1));
  await assert.rejects(registry.next(id, 100));
  assert.throws(() => registry.send(id, reviewExecute(2)), /poisoned|reconciliation/);
  assert.equal(registry.size(), 1, 'unconfirmed host stays tracked for cleanup');
});

test('review: EOF closes the session before another cell can start', async () => {
  const registry = new CodeModeSessionRegistry(new ExecutionEvidenceStore(), () => reviewHost(async () => null));
  const id = (await registry.create('/tmp')).sessionId;
  registry.send(id, reviewExecute(1));
  assert.equal((await registry.next(id, 100)).eof, true);
  assert.throws(() => registry.send(id, reviewExecute(2)), /unknown|closed/);
});

test('review: failed explicit termination makes the session unusable', async () => {
  const registry = new CodeModeSessionRegistry(new ExecutionEvidenceStore(), () => reviewHost(async () => null, async () => false));
  const id = (await registry.create('/tmp')).sessionId;
  assert.equal(await registry.terminate(id), false);
  assert.throws(() => registry.send(id, reviewExecute(1)), /poisoned/);
});

test('review: readiness error is preserved and an unclosed host remains eligible for reaping', async () => {
  let attempts = 0;
  const host = reviewHost(async () => null, async () => { attempts += 1; if (attempts === 1) throw new Error('termination failed'); return true; });
  host.ready = async () => { throw new Error('readiness failed'); };
  const registry = new CodeModeSessionRegistry(new ExecutionEvidenceStore(), () => host);
  await assert.rejects(registry.create('/tmp'), /readiness failed/);
  assert.equal(await registry.sweepIdle(), 1);
  assert.equal(attempts, 2);
});

test('review: negative tool identifiers are rejected as protocol failures', async () => {
  const registry = new CodeModeSessionRegistry(new ExecutionEvidenceStore(), () => reviewHost(async () => Buffer.from('{"type":"tool_call","cell_id":1,"id":-1,"name":"read"}')));
  const id = (await registry.create('/tmp')).sessionId;
  registry.send(id, reviewExecute(1));
  await assert.rejects(registry.next(id, 100), /tool_call/);
});

test('review: same-name calls retain their IDs when results arrive out of order', async () => {
  const frames = [
    Buffer.from('{"type":"tool_call","cell_id":1,"id":1,"name":"read"}'),
    Buffer.from('{"type":"tool_call","cell_id":1,"id":2,"name":"read"}'),
    Buffer.from('{"type":"done","cell_id":1}'),
  ];
  const evidence = new ExecutionEvidenceStore();
  const registry = new CodeModeSessionRegistry(evidence, () => reviewHost(async () => frames.shift() ?? null));
  const id = (await registry.create('/tmp')).sessionId;
  try {
    registry.send(id, reviewExecute(1));
    await registry.next(id, 100);
    await registry.next(id, 100);
    for (const call of [2, 1]) registry.send(id, { type: 'tool_result', cell_id: 1, id: call,
      success: true, evidence_schema: 'hsm.code_mode_tool_result.v2', outcome: { status: 'succeeded' }, cleanup: 'not_required' });
    await registry.next(id, 100);
    assert.deepEqual(evidence.get(`code-mode:${id}:1`)?.toolResults.map(result => (result as unknown as { callId: number }).callId), [2, 1]);
  } finally { await registry.terminate(id); }
});

test('review: in-flight session creation is included in the host capacity', async () => {
  let release!: () => void;
  const gate = new Promise<void>(resolve => { release = resolve; });
  const registry = new CodeModeSessionRegistry(new ExecutionEvidenceStore(), () => {
    const host = reviewHost(async () => null);
    host.ready = async () => { await gate; return { mechanism: EXPECTED_KERNEL_MECHANISM, profile: 'code-mode', enforced: true }; };
    return host;
  });
  const creating = Array.from({ length: 32 }, () => registry.create('/tmp'));
  const overflow = registry.create('/tmp');
  try {
    await assert.rejects(Promise.race([
      overflow,
      new Promise<never>((_, reject) => setImmediate(() => reject(new Error('admission was not bounded')))),
    ]), /code-mode session capacity exhausted/);
  } finally {
    release();
    for (const result of await Promise.allSettled([...creating, overflow])) {
      if (result.status === 'fulfilled') await registry.terminate(result.value.sessionId);
    }
  }
});

test('review: failed execute delivery poisons the session', async () => {
  const host = reviewHost(async () => null, async () => false);
  host.sendLine = () => { throw new Error('stdin is closed'); };
  const registry = new CodeModeSessionRegistry(new ExecutionEvidenceStore(), () => host);
  const id = (await registry.create('/tmp')).sessionId;
  assert.throws(() => registry.send(id, reviewExecute(1)), /stdin is closed/);
  assert.throws(() => registry.send(id, reviewExecute(2)), /poisoned/);
  assert.equal(await registry.terminate(id), false);
});
