import { env, exports } from "cloudflare:workers";
import { runDurableObjectAlarm, runInDurableObject } from "cloudflare:test";
import { fauxAssistantMessage, fauxToolCall, type JsonObject, type TranscriptContext } from "@earendil-works/pi-ai";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { GOVERNANCE_DOC, type PiAgent, type WorldSweep } from "../src/agent.ts";
import { pump, type Summarize } from "../src/optchat/compactor.ts";
import { DEFAULT_MEMORY_CONFIG, type MemoryConfig, OptChatMemory, partCount, partStart, type WorldEvent, worldEventText } from "../src/optchat/memory.ts";
import { agentStub, BASE_GRANT, call, COMPANY_ID, FakeCompanyOs, GRANT, RUN_ID, scriptModels } from "./helpers.ts";

let fake: FakeCompanyOs;
beforeEach(() => {
  fake = new FakeCompanyOs();
  fake.install();
});
afterEach(() => {
  vi.restoreAllMocks();
});

// ------------------------------------------------------------------ tools

const WORLD = `/api/company/companies/${COMPANY_ID}/world`;

function lastToolResult(context: TranscriptContext) {
  const result = [...context.messages].reverse().find((message) => message.role === "toolResult");
  if (!result || result.role !== "toolResult") throw new Error("no tool result in the context");
  return { text: result.content.map((part) => ("text" in part ? part.text : "")).join(""), isError: result.isError };
}

/** One turn in which the model calls `tool` with `args`; returns what the model saw as the result. */
async function turnCalling(stub: ReturnType<typeof agentStub>["stub"], name: string, tool: string, args: JsonObject) {
  const seen: TranscriptContext[] = [];
  await scriptModels(stub, [
    (context) => {
      seen.push(context);
      return fauxAssistantMessage(fauxToolCall(tool, args), { stopReason: "toolUse" });
    },
    (context) => {
      seen.push(context);
      return fauxAssistantMessage("reported");
    },
  ]);
  await call(stub, "chat", name, { text: `please run ${tool}` });
  return lastToolResult(seen[1]!);
}

/** The route paths the fake saw, minus the authorize/settle bookkeeping. */
function routes(): string[] {
  return fake.requests
    .filter((request) => !request.path.includes("/capability-actions/"))
    .map((request) => `${request.method} ${request.path.replace(`/api/company/companies/${COMPANY_ID}`, "")}${request.query}`);
}

function authorization(): { tool_name: string; risk_score: number } {
  const authorize = fake.requests.find((request) => request.path.endsWith("/authorize"));
  return authorize!.body as { tool_name: string; risk_score: number };
}

async function bound() {
  const agent = agentStub();
  await call(agent.stub, "bindRun", agent.name, GRANT);
  return agent;
}

describe("world tools", () => {
  it("world_inspect reads the world, and the guide only when asked, under one authorized action", async () => {
    const { name, stub } = await bound();
    const plain = await turnCalling(stub, name, "world_inspect", {});
    expect(plain.isError).toBe(false);
    expect(plain.text).toContain("invoice-total");
    expect(authorization()).toMatchObject({ tool_name: "company_os_world_inspect", risk_score: 0 });
    expect(routes()).toEqual([`GET /world`]);
    expect(fake.settled).toMatchObject([{ outcome: "success" }]);

    fake.requests.length = 0;
    fake.settled.length = 0;
    const withGuide = await turnCalling(stub, name, "world_inspect", { include_guide: true });
    expect(withGuide.text).toContain("THE LANGUAGE GUIDE");
    expect(routes()).toEqual(["GET /world", "GET /world/guide"]);
    expect(fake.requests.filter((request) => request.path.endsWith("/authorize"))).toHaveLength(1);
    expect(fake.settled).toHaveLength(1);
    const [, first] = fake.requests;
    expect(first!.headers["x-hsm-run-tool-name"]).toBe("company_os_world_inspect");
    // Company OS admits the route by principal token; the grant headers ride on top.
    expect(first!.headers["x-hsm-principal-token"]).toBe("test-principal-token");
    expect(first!.headers["x-hsm-principal-company-id"]).toBe(COMPANY_ID);
  });

  it("world_history reads versions and events of one definition at risk 0", async () => {
    const { name, stub } = await bound();
    const result = await turnCalling(stub, name, "world_history", { name: "invoice total" });
    expect(result.isError).toBe(false);
    expect(authorization()).toMatchObject({ tool_name: "company_os_world_history", risk_score: 0 });
    expect(routes()).toEqual(["GET /world/definitions?name=invoice%20total&limit=50", "GET /world/events?name=invoice%20total&limit=20"]);
    expect(result.text).toContain('"versions"');
    expect(result.text).toContain('"events"');
  });

  it("world_history retrieves exact retained repair context under the signed broker", async () => {
    const { name, stub } = await bound();
    const episode = "44444444-4444-4444-8444-444444444444";
    const result = await turnCalling(stub, name, "world_history", { repair_episode_id: episode });
    expect(result.isError).toBe(false);
    expect(routes()).toEqual([`GET /world/repairs/${episode}/context`]);
    expect(result.text).toContain('"now_ms":123');
    expect(result.text).toContain('"state":{"safe/a":1}');
    expect(result.text).toContain('"heads"');
    expect(authorization()).toMatchObject({ tool_name: "company_os_world_history", risk_score: 0 });
    expect(fake.settled).toMatchObject([{ outcome: "success" }]);
  });

  it("world_propose posts the definition, with repair fields only when given, at risk 0.5", async () => {
    const { name, stub } = await bound();
    const plain = { source: '(defn f "d" [x] x)', examples: [{ args: [1], expect: 1 }], intent: "echo" };
    const result = await turnCalling(stub, name, "world_propose", plain);
    expect(result.isError).toBe(false);
    expect(result.text).toContain('"status":"proposed"');
    expect(authorization()).toMatchObject({ tool_name: "company_os_world_propose", risk_score: 0.5 });
    expect(fake.requests.find((request) => request.path === `${WORLD}/definitions`)!.body).toEqual(plain);

    fake.requests.length = 0;
    const repair = {
      ...plain,
      repairs_version_id: "44444444-4444-4444-8444-444444444444",
      repair_of_error: { event_id: "55555555-5555-4555-8555-555555555555", error: { kind: "runtime", message: "division by zero" }, args: [10, 0] },
    };
    await turnCalling(stub, name, "world_propose", repair);
    expect(fake.requests.find((request) => request.path === `${WORLD}/definitions`)!.body).toEqual(repair);
  });

  it("returns a 422 check report to the model as a result, not an error, and settles the action as a success", async () => {
    const { name, stub } = await bound();
    fake.worldProposeStatus = 422;
    const result = await turnCalling(stub, name, "world_propose", { source: '(defn f "d" [x] (+ x 2))', examples: [{ args: [2], expect: 5 }] });
    expect(result.isError).toBe(false);
    expect(result.text).toContain('"http_status":422');
    expect(result.text).toContain("example 0 expected 5, got 4");
    expect(fake.settled).toMatchObject([{ outcome: "success" }]);
  });

  it("still treats other HTTP failures as errors and settles them as such", async () => {
    const { name, stub } = await bound();
    fake.worldEventsStatus = 500;
    const result = await turnCalling(stub, name, "world_history", { name: "f" });
    expect(result.isError).toBe(true);
    expect(result.text).toContain("failed with HTTP 500");
    expect(fake.settled).toMatchObject([{ outcome: "error" }]);
  });

  it("world_call runs a definition by name or an expression at risk 0.5, and refuses an ambiguous call without asking Company OS", async () => {
    const { name, stub } = await bound();
    const named = await turnCalling(stub, name, "world_call", { name: "invoice-total", args: [10, 2] });
    expect(named.isError).toBe(false);
    expect(named.text).toContain('"value":42');
    expect(authorization()).toMatchObject({ tool_name: "company_os_world_call", risk_score: 0.5 });
    expect(fake.requests.find((request) => request.path === `${WORLD}/calls`)!.body).toEqual({ name: "invoice-total", args: [10, 2] });

    fake.requests.length = 0;
    await turnCalling(stub, name, "world_call", { expression: "(invoice-total 1 2)" });
    expect(fake.requests.find((request) => request.path === `${WORLD}/calls`)!.body).toEqual({ expression: "(invoice-total 1 2)" });

    fake.requests.length = 0;
    const both = await turnCalling(stub, name, "world_call", { name: "invoice-total", expression: "(x)" });
    expect(both.isError).toBe(true);
    expect(fake.requests).toEqual([]);
  });

  it("forwards dry_run and reports exact inner world approvals without claiming effects", async () => {
    const { name, stub } = await bound();
    await turnCalling(stub, name, "world_call", { name: "put!", args: ["safe/a", 3], dry_run: true });
    expect(fake.requests.find((request) => request.path === `${WORLD}/calls`)!.body).toEqual({ name: "put!", args: ["safe/a", 3], dry_run: true });
    let code = "world_call_approval_required";
    const original = vi.mocked(globalThis.fetch).getMockImplementation()!;
    vi.mocked(globalThis.fetch).mockImplementation(async (...args) => {
      const url = new URL(typeof args[0] === "string" ? args[0] : args[0] instanceof URL ? args[0].href : args[0].url);
      if (url.pathname === `${WORLD}/calls`) {
        return Response.json({ code, approval_request_id: "world-approval-1" }, { status: 403 });
      }
      return original(...args);
    });
    fake.settled.length = 0;
    const waiting = await turnCalling(stub, name, "world_call", { name: "put!", args: ["safe/a", 3] });
    expect(waiting.isError).toBe(false);
    expect(waiting.text).toContain("approval_request_id world-approval-1");
    expect(waiting.text).toContain("That call did not execute; earlier completed calls retain their receipts");
    expect(waiting.text).not.toContain('"value"');
    expect(fake.settled).toMatchObject([{ outcome: "error" }]);
    code = "world_call_approval_rejected";
    const rejected = await turnCalling(stub, name, "world_call", { name: "put!", args: ["safe/a", 3] });
    expect(rejected.isError).toBe(true);
    expect(rejected.text).toContain("rejected this exact world call");
    expect(rejected.text).toContain("approval_request_id world-approval-1");
    expect(rejected.text).toContain("That pending call was not executed; previously completed calls retain their receipts");
  });

  it("does nothing for a world tool that needs approval, is denied, or has no grant", async () => {
    const { name, stub } = await bound();
    fake.mcpDecision = "require_approval";
    const waiting = await turnCalling(stub, name, "world_call", { name: "invoice-total" });
    expect(waiting.text).toMatch(/requires a human approval .*That call did not execute; earlier completed calls retain their receipts/);
    fake.mcpDecision = "deny";
    const denied = await turnCalling(stub, name, "world_propose", { source: "(defn f)", examples: [] });
    expect(denied.text).toBe("Company OS refused company_os_world_propose: refused by company policy. That call did not execute; earlier completed calls retain their receipts.");
    expect(fake.requests.every((request) => request.path.endsWith("/authorize"))).toBe(true);
    expect(fake.settled).toEqual([]);

    fake.requests.length = 0;
    const loose = agentStub();
    const unbound = await turnCalling(loose.stub, loose.name, "world_inspect", {});
    expect(unbound.text).toContain("Company OS is not connected");
    expect(fake.requests).toEqual([]);
  });

  it("tells the model where the guide is and that it cannot accept definitions", () => {
    expect(GOVERNANCE_DOC).toContain("world_inspect with include_guide set to true");
    expect(GOVERNANCE_DOC).toContain("You can never accept a definition");
    expect(GOVERNANCE_DOC).toContain("repairs_version_id and repair_of_error");
  });
});

// ------------------------------------------------------------------ memory

const CONFIG: MemoryConfig = { ...DEFAULT_MEMORY_CONFIG, node: 64, view: 400, tries: 3 };

async function withMemory<T>(fn: (memory: OptChatMemory, sql: SqlStorage) => T | Promise<T>, config = CONFIG): Promise<T> {
  const stub = env.PI_AGENT.get(env.PI_AGENT.idFromName(`world-memory-${crypto.randomUUID()}`));
  return runInDurableObject(stub, (_instance, state) => fn(new OptChatMemory(state.storage.sql, config), state.storage.sql));
}

function worldEvent(kind: string, name: string, payload: WorldEvent["payload"] = {}, at = "2026-10-07T10:00:00.000Z", extra: Partial<WorldEvent> = {}): WorldEvent {
  return { id: crypto.randomUUID(), kind, name, version_id: null, actor: "alice", actor_kind: "human", payload, created_at: at, ...extra };
}

describe("OptChat world messages", () => {
  it("writes a compact human-readable line per event kind", () => {
    expect(worldEventText(worldEvent("accepted", "invoice-total", { version: 2 }))).toBe("accepted invoice-total v2 by alice");
    expect(worldEventText(worldEvent("accepted", "invoice-total", {}, undefined, { version_id: "abcdef12-0000-4000-8000-000000000000" }))).toBe("accepted invoice-total version abcdef12 by alice");
    expect(worldEventText(worldEvent("call_failed", "invoice-total", { error: { kind: "runtime", message: "division by zero" }, args: [10, 0] }))).toBe(
      "invoice-total call failed: division by zero (args [10,0])",
    );
    expect(worldEventText(worldEvent("call_failed", "invoice-total", { error: { kind: "fuel" } }))).toBe("invoice-total call failed: fuel");
    expect(worldEventText(worldEvent("proposed", "f", { version: 3, checks_passed: false }))).toBe("proposed f v3 by alice (checks failed)");
    expect(worldEventText(worldEvent("rejected", "f", { version: 3, note: "too slow" }))).toBe("rejected f v3 by alice: too slow");
    expect(worldEventText(worldEvent("retired", "f"))).toBe("retired f by alice");
    expect(worldEventText(worldEvent("requested", "", { intent: "keep a running total" }))).toBe("requested: keep a running total by alice");
    expect(worldEventText(worldEvent("something_new", "f"))).toBe("something new f by alice");
  });

  it("projects each event once, oldest first, dated by the event", async () => {
    await withMemory((memory) => {
      memory.append("user", "hello", "k0");
      // Company OS answers newest first.
      const newest = worldEvent("accepted", "f", { version: 2 }, "2026-10-07T12:00:00.000Z");
      const oldest = worldEvent("proposed", "f", { version: 2, checks_passed: true }, "2026-10-07T11:00:00.000Z");
      expect(memory.projectWorldEvents([newest, oldest])).toEqual({ appended: 2, skipped: 0 });
      expect(memory.message(1)).toMatchObject({ kind: "world", text: "proposed f v2 by alice (checks passed)", date: "2026-10-07T11:00:00.000Z" });
      expect(memory.message(2)).toMatchObject({ kind: "world", text: "accepted f v2 by alice" });

      // A repeated or overlapping fetch appends only what is new.
      const later = worldEvent("retired", "f", {}, "2026-10-07T13:00:00.000Z");
      expect(memory.projectWorldEvents([later, newest, oldest])).toEqual({ appended: 1, skipped: 2 });
      expect(memory.projectWorldEvents([later, newest, oldest])).toEqual({ appended: 0, skipped: 3 });
      expect(memory.count()).toBe(4);
      expect(memory.hasSource(`world:${newest.id}`)).toBe(true);
    });
  });

  it("is append-only like every other kind", async () => {
    await withMemory((memory, sql) => {
      memory.projectWorldEvents([worldEvent("accepted", "f", { version: 1 })]);
      expect(() => sql.exec("UPDATE optchat_messages SET text = 'x' WHERE i = 0")).toThrow(/append-only/);
      expect(() => sql.exec("DELETE FROM optchat_messages WHERE i = 0")).toThrow(/append-only/);
      expect(() => sql.exec("INSERT INTO optchat_messages (i, kind, text, size, date, source_key) VALUES (1, 'bogus', 'x', 1, 'd', 'k')")).toThrow(/CHECK/);
    });
  });

  it("survives compaction: summaries cover world history, the events stay whole, and re-projection adds nothing", async () => {
    const summarize: Summarize = async ({ turns }) => {
      const last = turns[turns.length - 1]!.text;
      const body = last.slice(last.lastIndexOf("bytes:\n") + 7);
      const lines = body.split("\n");
      return last.includes("Merge these two lines") ? `m(${lines[0]!.slice(0, 22)}|${lines[1]!.slice(0, 22)})` : `s(${body.slice(0, 40)})`;
    };
    await withMemory(async (memory) => {
      const events = Array.from({ length: 12 }, (_, n) =>
        worldEvent("call_failed", "invoice-total", { error: { kind: "runtime", message: `division by zero in step ${n}` }, args: [n, 0, "padding ".repeat(6)] }, `2026-10-07T10:${String(n).padStart(2, "0")}:00.000Z`),
      );
      memory.projectWorldEvents([...events].reverse());
      for (let round = 0; round < 40 && !memory.settled(); round++) {
        const result = await pump(memory, summarize, { agentName: "Pi", deadline: Date.now() + 20_000 });
        if (result.built === 0) break;
      }
      expect(memory.settled()).toBe(true);
      let next = 0;
      for (const part of memory.view()) {
        expect(partStart(part)).toBe(next);
        next = partStart(part) + partCount(part);
      }
      expect(next).toBe(12);
      // Batching may merge message 6 into an older line; its leaf summary stays one zoom away.
      expect(memory.render()).toContain("world: invoice-t");
      expect(memory.zoom(6, 2)).toContain("6+1|s(world: invoice-total call failed: divisi)");
      expect(memory.zoom(3, 1)).toContain("world: invoice-total call failed: division by zero in step 3");

      const count = memory.count();
      expect(memory.projectWorldEvents(events)).toEqual({ appended: 0, skipped: 12 });
      expect(memory.count()).toBe(count);
    });
  });
});

describe("OptChat kind migration", () => {
  const OLD_MESSAGES = `
    CREATE TABLE optchat_messages (
      i INTEGER PRIMARY KEY,
      kind TEXT NOT NULL CHECK (kind IN ('user','talk','tool','echo','note')),
      text TEXT NOT NULL,
      size INTEGER NOT NULL,
      date TEXT NOT NULL,
      source_key TEXT NOT NULL UNIQUE
    );
    CREATE TRIGGER optchat_messages_dense BEFORE INSERT ON optchat_messages
    WHEN NEW.i <> (SELECT COUNT(*) FROM optchat_messages)
    BEGIN SELECT RAISE(ABORT, 'optchat log is dense and append-only'); END;
    CREATE TRIGGER optchat_messages_no_update BEFORE UPDATE ON optchat_messages
    BEGIN SELECT RAISE(ABORT, 'optchat log is append-only'); END;
    CREATE TRIGGER optchat_messages_no_delete BEFORE DELETE ON optchat_messages
    BEGIN SELECT RAISE(ABORT, 'optchat log is append-only'); END;`;

  /** Turn a database made by the current schema into one made before the `world` kind existed. */
  function downgrade(sql: SqlStorage): void {
    sql.exec("CREATE TABLE messages_copy AS SELECT * FROM optchat_messages");
    sql.exec("DROP TABLE optchat_messages");
    for (const statement of OLD_MESSAGES.split(/;\s*\n\s*(?=CREATE)/)) sql.exec(statement.replace(/;\s*$/, ""));
    sql.exec("INSERT INTO optchat_messages SELECT * FROM messages_copy ORDER BY i");
    sql.exec("DROP TABLE messages_copy");
  }

  it("upgrades an existing database without losing messages, tree nodes or the append-only guarantees", async () => {
    await withMemory((first, sql) => {
      first.append("user", "remember the code word", "entry:1:0");
      first.append("talk", "noted", "entry:2:0");
      first.append("echo", "tool said ok", "entry:3:0");
      const before = [0, 1, 2].map((i) => first.message(i));
      downgrade(sql);
      expect(() => sql.exec("INSERT INTO optchat_messages (i, kind, text, size, date, source_key) VALUES (3, 'world', 'x', 1, 'd', 'w')")).toThrow(/CHECK/);

      const memory = new OptChatMemory(sql, CONFIG);
      expect([0, 1, 2].map((i) => memory.message(i))).toEqual(before);
      expect(memory.node(0, 1)).toMatchObject({ text: "talk: noted" });
      expect(memory.append("user", "again", "entry:1:0")).toEqual({ i: 0, duplicate: true });
      expect(memory.projectWorldEvents([worldEvent("accepted", "f", { version: 1 })])).toEqual({ appended: 1, skipped: 0 });
      expect(memory.message(3)).toMatchObject({ kind: "world" });
      expect(memory.node(0, 3)).toMatchObject({ text: "world: accepted f v1 by alice" });
      expect(() => sql.exec("UPDATE optchat_messages SET text = 'x' WHERE i = 0")).toThrow(/append-only/);
      expect(() => sql.exec("DELETE FROM optchat_messages WHERE i = 0")).toThrow(/append-only/);
      expect(() => sql.exec("INSERT INTO optchat_messages (i, kind, text, size, date, source_key) VALUES (9, 'user', 'x', 1, 'd', 'k9')")).toThrow(/dense/);
      expect(sql.exec("SELECT name FROM sqlite_master WHERE name = 'messages_copy' OR name = 'optchat_messages_copy'").toArray()).toEqual([]);

      // Opening an upgraded database again changes nothing.
      expect(new OptChatMemory(sql, CONFIG).count()).toBe(4);
    });
  });
});

// ------------------------------------------------------------------ steward

type Stub = ReturnType<typeof agentStub>["stub"];

async function sweep(stub: Stub): Promise<WorldSweep> {
  return runInDurableObject(stub, async (instance: PiAgent) => instance.sweepWorld());
}

async function inbox(stub: Stub): Promise<string[]> {
  return runInDurableObject(stub, (_instance, state) => state.storage.sql.exec<{ text: string }>("SELECT text FROM pi_inbox ORDER BY seq").toArray().map((row) => row.text));
}

async function enable(stub: Stub, name: string) {
  return call(stub, "setWorldSteward", name, true);
}

const soon = (ms: number) => new Date(Date.now() + ms);
const failure = (name: string, ms: number, error = "division by zero", args: unknown[] = [10, 0]) =>
  fake.addWorldEvent("call_failed", name, { ok: false, error: { kind: "runtime", message: error, stack: [name] }, args }, soon(ms), { version_id: "66666666-6666-4666-8666-666666666666" });

describe("world steward", () => {
  it("observes all failures without independently scheduling repair inference", async () => {
    const { name, stub } = await bound();
    await enable(stub, name);
    failure("invoice-total", 1_000);
    fake.addWorldEvent("call_failed", "f", { error: { message: "same actor" } }, soon(2_000), { actor: `run:${RUN_ID}` });
    expect(await sweep(stub)).toMatchObject({ status: "done", projected: 2, enqueued: 0, ownSkipped: 0 });
    expect(await inbox(stub)).toEqual([]);
    expect(await sweep(stub)).toMatchObject({ projected: 0, enqueued: 0 });
    const log = await call(stub, "log", name, 0, 50);
    expect(log.messages.filter((message) => message.kind === "world")).toHaveLength(2);
    expect((await call(stub, "status", name)).worldSteward).toMatchObject({ mode: "observer", legacyPending: 0 });
  });

  it("catches up more than 500 events with concurrent sweeps and commit order instead of timestamps", async () => {
    const { name, stub } = await bound();
    await enable(stub, name);
    for (let i = 0; i < 603; i++) fake.addWorldEvent("accepted", `f-${i}`, {}, new Date("2020-01-01T00:00:00Z"));
    const results = await Promise.all([sweep(stub), sweep(stub)]);
    expect(results.reduce((sum, result) => sum + result.projected, 0)).toBe(603);
    expect((await call(stub, "status", name)).worldSteward.cursor).toBe(603);
    fake.addWorldEvent("accepted", "late commit", {}, new Date("2010-01-01T00:00:00Z"));
    expect(await sweep(stub)).toMatchObject({ projected: 1 });
    const first = await call(stub, "log", name, 0, 500);
    const second = await call(stub, "log", name, 500, 500);
    expect([...first.messages, ...second.messages].filter((message) => message.kind === "world")).toHaveLength(604);
    expect(await inbox(stub)).toEqual([]);
  });

  it("keeps legacy queued repair work visible and quarantined while ordinary chat still runs", async () => {
    const { name, stub } = await bound();
    await runInDurableObject(stub, (_instance, state) => {
      state.storage.sql.exec("INSERT INTO pi_inbox (request_id, text, created_at) VALUES (?, ?, ?)", "world-repair:legacy", "legacy failure awaiting reviewed disposition", new Date().toISOString());
    });
    const prompts: string[] = [];
    await scriptModels(stub, [(context) => {
      prompts.push(JSON.stringify(context.messages));
      return fauxAssistantMessage("ordinary response");
    }]);
    await call(stub, "chat", name, { text: "ordinary request" });
    expect(prompts).toHaveLength(1);
    expect(prompts[0]).not.toContain("legacy failure awaiting reviewed disposition");
    expect(await inbox(stub)).toEqual(["legacy failure awaiting reviewed disposition"]);
    expect((await call(stub, "status", name)).worldSteward).toMatchObject({ legacyPending: 1, cutover: "review_required" });
  });

  it("alarm sweeps preserve memory without issuing a model repair proposal", async () => {
    const { name, stub } = await bound();
    await enable(stub, name);
    failure("invoice-total", 2_000);
    let invocations = 0;
    await scriptModels(stub, [() => { invocations++; return fauxAssistantMessage("unexpected repair"); }]);
    expect(await runDurableObjectAlarm(stub)).toBe(true);
    expect(invocations).toBe(0);
    expect(fake.requests.some((request) => request.path === `${WORLD}/definitions`)).toBe(false);
    expect((await call(stub, "log", name, 0, 50)).messages.filter((message) => message.kind === "world")).toHaveLength(1);
  });

  it("reports read failures and retries without losing recorded history", async () => {
    const { name, stub } = await bound();
    await enable(stub, name);
    failure("f", 2_000);
    fake.worldEventsStatus = 503;
    expect(await sweep(stub)).toMatchObject({ status: "error", reason: expect.stringContaining("HTTP 503") });
    fake.worldEventsStatus = 200;
    expect(await sweep(stub)).toMatchObject({ status: "done", projected: 1, enqueued: 0 });
  });

  it("never rings the approval doorbell when the bound grant cannot read the world", async () => {
    const agent = agentStub();
    fake.grant = BASE_GRANT;
    await call(agent.stub, "bindRun", agent.name, BASE_GRANT);
    await enable(agent.stub, agent.name);
    fake.requests.length = 0;
    expect(await sweep(agent.stub)).toMatchObject({ status: "refused", reason: expect.stringContaining("company_os:tools"), projected: 0 });
    expect(fake.requests.filter((request) => request.path.endsWith("/authorize"))).toEqual([]);
    expect(fake.pendingApprovals()).toEqual([]);
  });

  it("does no observation after disable or when Company OS refuses authority", async () => {
    const { name, stub } = await bound();
    await enable(stub, name);
    fake.mcpDecision = "deny";
    expect(await sweep(stub)).toMatchObject({ status: "refused", enqueued: 0 });
    await call(stub, "setWorldSteward", name, false);
    expect(await sweep(stub)).toMatchObject({ status: "disabled" });
  });
});

// ------------------------------------------------------------------ operator route

describe("world steward operator route", () => {
  const token = "test-operator-token-0123456789abcdef";
  const worker = (exports as unknown as { default: Fetcher }).default;
  const http = async (path: string, init: RequestInit = {}) => {
    const response = await worker.fetch(new Request(`https://pi.test${path}`, init));
    const text = await response.text();
    return { status: response.status, body: text ? JSON.parse(text) : null };
  };
  const put = (agent: string, body: unknown, auth = true) =>
    http(`/agents/${agent}/world-steward`, { method: "PUT", headers: auth ? { authorization: `Bearer ${token}` } : {}, body: JSON.stringify(body) });

  it("needs the operator token, a boolean, and shows in status", async () => {
    const agent = `steward-${crypto.randomUUID().slice(0, 8)}`;
    expect((await put(agent, { enabled: true }, false)).status).toBe(401);
    expect((await put(agent, { enabled: "yes" })).status).toBe(400);
    expect((await put(agent, {})).status).toBe(400);
    const on = await put(agent, { enabled: true });
    expect(on).toMatchObject({ status: 200, body: { enabled: true, repairsQueued: 0 } });
    const status = await http(`/agents/${agent}/status`, { headers: { authorization: `Bearer ${token}` } });
    expect(status.body.worldSteward).toMatchObject({ enabled: true });
    expect((await put(agent, { enabled: false })).body).toMatchObject({ enabled: false });
  });
});
