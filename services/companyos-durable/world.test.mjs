import assert from "node:assert/strict";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { DatabaseSync } from "node:sqlite";
import { Memory } from "./memory.mjs";
import {
  createWorldSync, fetchWorldEvents, formatWorld, projectWorldEvents, worldCommand, worldFromEnv, worldSettings, worldText,
} from "./world.mjs";

async function tempPath(t) {
  const dir = await mkdtemp(join(tmpdir(), "companyos-world-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  return join(dir, "memory.sqlite");
}

// Every world line is short enough to be its own node, so the compressor is never called.
const noCompressor = async () => { throw new Error("the compressor must not run for world lines"); };
const openMemory = async (t, path) => {
  const memory = Memory.open(path ?? await tempPath(t), { summarize: noCompressor });
  t.after(() => memory.close());
  return memory;
};
const lines = (memory) => memory.log.map(message => `${message.kind}: ${message.text}`);

const ev = (id, kind, name, extra = {}) => ({
  id, kind, name, version_id: null, actor: "alice", actor_kind: "human", payload: {},
  created_at: `2026-10-0${1 + (Number(id.replace(/\D/g, "")) % 8)}T10:00:00Z`, ...extra,
});

const CREDENTIALS = {
  COMPANYOS_WORLD_SYNC: "1", HSM_COMPANY_ID: "c-1", HSM_PRINCIPAL_TOKEN: "principal-secret", HSM_COMPANY_API_BEARER_TOKEN: "bearer-secret",
};

/** A fetch that records requests and answers from a mutable list of events (newest first). */
function fakeServer({ events = [], definitions = [], pending_review = 0 } = {}) {
  const server = { requests: [], events, definitions, pending_review, fail: undefined };
  server.fetch = async (url, init) => {
    server.requests.push({ url: String(url), headers: init.headers, method: init.method });
    if (server.fail) throw server.fail;
    const parsed = new URL(url);
    let body;
    if (parsed.pathname.endsWith("/world/projection")) {
      const after = Number(parsed.searchParams.get("after") ?? 0);
      const limit = Number(parsed.searchParams.get("limit") ?? 100);
      const all = [...server.events].reverse().map((event, index) => ({ ...event, sequence: index + 1 }));
      const entries = all.filter(event => event.sequence > after).slice(0, limit);
      const cursor = entries.at(-1)?.sequence ?? after;
      body = { entries, cursor, has_more: cursor < all.length, gap: false };
    } else body = String(url).includes("/world/events") ? { events: server.events.slice(0, Number(parsed.searchParams.get("limit") ?? 100)) }
      : { definitions: server.definitions, pending_review: server.pending_review };
    return { ok: true, status: 200, json: async () => body };
  };
  return server;
}

test("events render as compact readable lines", () => {
  assert.equal(worldText({ ...ev("e1", "accepted", "invoice-total"), payload: { version: 2 } }), "world: accepted invoice-total v2 by alice");
  assert.equal(
    worldText(ev("e2", "call_failed", "invoice-total", { payload: { error: { kind: "runtime", message: "division by zero", stack: ["invoice-total"] }, args: [10, 0] } })),
    "world: invoice-total call failed: division by zero (args [10,0])",
  );
  assert.equal(worldText(ev("e3", "rolled_back", "record-sale!")), "world: rolled back record-sale! by alice");
  assert.equal(worldText(ev("e4", "rejected", "f", { payload: { note: "too broad" } })), "world: rejected f by alice (too broad)");
  assert.equal(worldText(ev("e5", "proposed", "f", { payload: { version: 3, checks_passed: false } })), "world: proposed f v3 by alice (checks failed)");
  assert.equal(worldText(ev("e6", "call_failed", "g", { payload: { error: { kind: "fuel" } } })), "world: g call failed: fuel");
  const multiline = worldText(ev("e7", "requested", "sales", { payload: { intent: "keep a running\ntotal\n\nper region" } }));
  assert.equal(multiline, "world: requested sales by alice: keep a running total per region");
});

test("projection appends one world message per event id, oldest first, and never twice", async (t) => {
  const memory = await openMemory(t);
  // The API answers newest first.
  const events = [
    ev("e3", "called", "invoice-total", { created_at: "2026-10-07T12:00:00Z" }),
    ev("e2", "accepted", "invoice-total", { created_at: "2026-10-07T11:00:00Z", payload: { version: 1 } }),
    ev("e1", "proposed", "invoice-total", { created_at: "2026-10-07T10:00:00Z", payload: { version: 1, checks_passed: true } }),
  ];
  assert.equal(projectWorldEvents(memory, events), 3);
  assert.deepEqual(lines(memory), [
    "world: proposed invoice-total v1 by alice",
    "world: accepted invoice-total v1 by alice",
    "world: invoice-total called by alice",
  ]);
  assert.equal(memory.log[0].date, "2026-10-07T10:00:00.000Z", "the message carries the event's own time");
  assert.equal(memory.log.every(message => message.entry === null), true, "world messages are not conversation entries");

  assert.equal(projectWorldEvents(memory, events), 0, "replaying the same window appends nothing");
  const fresh = ev("e4", "retired", "invoice-total", { created_at: "2026-10-07T13:00:00Z" });
  assert.equal(projectWorldEvents(memory, [fresh, ...events]), 1, "an overlapping window appends only the new event");
  assert.equal(memory.count, 4);
  assert.equal(projectWorldEvents(memory, [fresh, fresh, { kind: "called", name: "no-id" }]), 0, "duplicates and id-less events are skipped");
  assert.equal(memory.hasKey("world:e4"), true);
});

test("a duplicate inside one batch is appended once", async (t) => {
  const memory = await openMemory(t);
  assert.equal(projectWorldEvents(memory, [ev("d1", "called", "f"), ev("d1", "called", "f")]), 1);
  assert.equal(memory.count, 1);
});

test("the dedupe key survives a restart and a failed append leaves no key behind", async (t) => {
  const path = await tempPath(t);
  const first = Memory.open(path, { summarize: noCompressor });
  projectWorldEvents(first, [ev("r1", "called", "f")]);
  // A transaction that fails after claiming the key rolls the claim back with the message.
  assert.throws(() => first.append([
    { kind: "world", text: "ok", key: "world:r2" },
    { kind: "world", text: null, key: "world:r3" }, // NOT NULL violation
  ]));
  assert.equal(first.hasKey("world:r2"), false, "the claimed key was rolled back");
  assert.equal(first.count, 1);
  first.close();

  const reopened = await openMemory(t, path);
  assert.equal(reopened.count, 1);
  assert.equal(projectWorldEvents(reopened, [ev("r1", "called", "f"), ev("r2", "called", "g")]), 1, "r1 is remembered across the restart; r2 is new");
  assert.deepEqual(lines(reopened), ["world: f called by alice", "world: g called by alice"]);
});

test("a database written before the world kind existed upgrades in place", async (t) => {
  const path = await tempPath(t);
  // The schema exactly as it was before this change: no keys table.
  const old = new DatabaseSync(path);
  old.exec(`
    CREATE TABLE messages (i INTEGER PRIMARY KEY, kind TEXT NOT NULL, text TEXT NOT NULL, size INTEGER NOT NULL, date TEXT NOT NULL, entry INTEGER);
    CREATE TABLE nodes (l INTEGER NOT NULL, i INTEGER NOT NULL, text TEXT NOT NULL, size INTEGER NOT NULL, PRIMARY KEY (l, i));
    CREATE TABLE turns (entry INTEGER PRIMARY KEY, parts TEXT NOT NULL);
    CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
    INSERT INTO messages VALUES (0, 'user', 'keep the schema', 24, '2026-10-01T00:00:00.000Z', 1);
    INSERT INTO messages VALUES (1, 'talk', 'ok', 8, '2026-10-01T00:00:01.000Z', 2);
    INSERT INTO meta VALUES ('projected', '2');`);
  assert.equal(old.prepare("SELECT name FROM sqlite_master WHERE name = 'keys'").get(), undefined);
  old.close();

  assert.equal(Memory.peek(path).projected, 2, "the old file is readable before the upgrade");
  const memory = await openMemory(t, path);
  assert.deepEqual(lines(memory), ["user: keep the schema", "talk: ok"], "existing messages are untouched");
  assert.equal(memory.projected, 2, "the conversation cursor is untouched");
  assert.equal(projectWorldEvents(memory, [ev("u1", "accepted", "f", { payload: { version: 1 } })]), 1);
  assert.deepEqual(lines(memory).at(-1), "world: accepted f v1 by alice");
  assert.equal(memory.projected, 2, "world messages do not move the conversation cursor");
  assert.equal(projectWorldEvents(memory, [ev("u1", "accepted", "f")]), 0);
  memory.close();

  const peeked = Memory.peek(path);
  assert.equal(peeked.count, 2, "peek counts conversation messages only, so world rows never look like a foreign conversation");
  assert.deepEqual({ ...peeked.last }, { kind: "talk", text: "ok", entry: 2 });
  const again = await openMemory(t, path);
  assert.equal(again.count, 3);
  assert.equal(again.hasKey("world:u1"), true);
});

test("a memory holding only world messages has nothing to reconcile against the conversation", async (t) => {
  const path = await tempPath(t);
  const memory = Memory.open(path, { summarize: noCompressor });
  projectWorldEvents(memory, [ev("w1", "called", "f")]);
  memory.close();
  const peeked = Memory.peek(path);
  assert.equal(peeked.projected, 0);
  assert.equal(peeked.count, 0);
  assert.equal(peeked.last, undefined);
});

test("the view shows world lines like any other message", async (t) => {
  const memory = await openMemory(t);
  memory.append([{ kind: "user", text: "why did the total fail?" }]);
  projectWorldEvents(memory, [ev("v1", "call_failed", "invoice-total", { payload: { error: { message: "division by zero" }, args: [10, 0] } })]);
  await memory.settle();
  assert.match(memory.render(), /world: invoice-total call failed: division by zero \(args \[10,0\]\)/);
  assert.equal(memory.zoom(1, 1), "1+0|world: invoice-total call failed: division by zero (args [10,0])");
});

test("sync is off by default, and asking for it without credentials says what is missing, not their values", async (t) => {
  const memory = await openMemory(t);
  const server = fakeServer({ events: [ev("s1", "called", "f")] });
  const warnings = [];
  const warn = (message) => warnings.push(message);

  assert.equal(worldFromEnv({ memory, env: {}, fetch: server.fetch, warn }).sync, undefined);
  const withoutFlag = { ...CREDENTIALS, COMPANYOS_WORLD_SYNC: undefined };
  assert.equal(worldFromEnv({ memory, env: withoutFlag, fetch: server.fetch, warn }).sync, undefined, "credentials alone do not turn it on");
  assert.equal(worldFromEnv({ memory, env: { ...CREDENTIALS, COMPANYOS_WORLD_SYNC: "true" }, fetch: server.fetch, warn }).sync, undefined, "only 1 enables it");
  assert.deepEqual(warnings, []);
  assert.equal(server.requests.length, 0, "nothing was requested");
  assert.equal(memory.count, 0);

  const half = worldFromEnv({ memory, env: { COMPANYOS_WORLD_SYNC: "1", HSM_COMPANY_ID: "c-1", HSM_PRINCIPAL_TOKEN: "principal-secret" }, fetch: server.fetch, warn });
  assert.equal(half.sync, undefined);
  assert.equal(warnings.length, 1);
  assert.match(warnings[0], /HSM_COMPANY_API_BEARER_TOKEN/);
  assert.doesNotMatch(warnings[0], /principal-secret/);
});

test("settings default the API base and keep credentials out of anything printable", () => {
  const { config, missing, syncRequested } = worldSettings(CREDENTIALS);
  assert.equal(syncRequested, true);
  assert.deepEqual(missing, []);
  assert.equal(config.apiBase, "http://127.0.0.1:3847");
  assert.equal(worldSettings({ ...CREDENTIALS, HSM_COMPANY_API_BASE: "https://cos.example.com/" }).config.apiBase, "https://cos.example.com", "a trailing slash is dropped");
  assert.deepEqual(worldSettings({}).missing, ["HSM_COMPANY_ID", "HSM_PRINCIPAL_TOKEN", "HSM_COMPANY_API_BEARER_TOKEN"]);
});

test("the sync sends the Company OS headers and projects events once across two runs", async (t) => {
  const memory = await openMemory(t);
  const server = fakeServer({ events: [
    ev("a2", "accepted", "invoice-total", { created_at: "2026-10-07T11:00:00Z", payload: { version: 1 } }),
    ev("a1", "proposed", "invoice-total", { created_at: "2026-10-07T10:00:00Z", payload: { version: 1, checks_passed: true } }),
  ] });
  const warnings = [];
  const { sync } = worldFromEnv({ memory, env: CREDENTIALS, fetch: server.fetch, warn: (message) => warnings.push(message) });
  assert.equal(typeof sync, "function");

  assert.equal(await sync(), true, "first run");
  assert.deepEqual(lines(memory), ["world: proposed invoice-total v1 by alice", "world: accepted invoice-total v1 by alice"]);
  const [request] = server.requests;
  assert.equal(request.method, "GET");
  assert.equal(request.url, "http://127.0.0.1:3847/api/company/companies/c-1/world/projection?after=0&limit=100");
  assert.equal(request.headers.authorization, "Bearer bearer-secret");
  assert.equal(request.headers["x-hsm-principal-token"], "principal-secret");
  assert.equal(request.headers["x-hsm-principal-company-id"], "c-1");

  // Second run: the same window plus one new event.
  server.events = [ev("a3", "call_failed", "invoice-total", { created_at: "2026-10-07T12:00:00Z", payload: { error: { message: "division by zero" }, args: [10, 0] } }), ...server.events];
  assert.equal(await sync(), true, "second run");
  assert.equal(memory.count, 3, "the two known events were not appended again");
  assert.equal(lines(memory).at(-1), "world: invoice-total call failed: division by zero (args [10,0])");
  assert.equal(await sync(), true, "third run with nothing new");
  assert.equal(memory.count, 3);
  assert.deepEqual(warnings, []);
});

test("a network failure never throws out of the turn: one short warning per outage, then it recovers", async (t) => {
  const memory = await openMemory(t);
  const server = fakeServer({ events: [ev("n1", "called", "f")] });
  const warnings = [];
  const sync = createWorldSync({
    memory, config: worldSettings(CREDENTIALS).config, fetch: server.fetch, warn: (message) => warnings.push(message),
  });

  server.fail = new TypeError("fetch failed");
  assert.equal(await sync(), false, "resolves, does not reject");
  assert.equal(await sync(), false);
  assert.equal(warnings.length, 1, "one warning for the whole outage");
  assert.match(warnings[0], /world sync skipped \(fetch failed\)/);
  for (const secret of ["bearer-secret", "principal-secret"]) assert.doesNotMatch(warnings[0], new RegExp(secret));
  assert.equal(memory.count, 0);

  server.fail = undefined;
  assert.equal(await sync(), true, "the next run after recovery projects");
  assert.equal(memory.count, 1);
  server.fail = new Error("boom");
  await sync();
  assert.equal(warnings.length, 2, "a new outage warns again");
});

test("an HTTP error or a malformed answer is also a skipped sync, not a thrown error", async (t) => {
  const memory = await openMemory(t);
  const warnings = [];
  const config = worldSettings(CREDENTIALS).config;
  const answer = (response) => async () => response;
  const run = async (response) => {
    const sync = createWorldSync({ memory, config, fetch: answer(response), warn: (message) => warnings.push(message) });
    return sync();
  };
  assert.equal(await run({ ok: false, status: 503, json: async () => ({}) }), false);
  assert.equal(await run({ ok: true, status: 200, json: async () => ({ nope: 1 }) }), false);
  assert.equal(await run({ ok: true, status: 200, json: async () => { throw new SyntaxError("Unexpected token"); } }), false);
  assert.equal(warnings.length, 3);
  assert.match(warnings[0], /HTTP 503/);
  await assert.rejects(fetchWorldEvents(config, { fetch: answer({ ok: false, status: 401 }) }), /HTTP 401/, "the plain fetch helper does report it");
  assert.equal(memory.count, 0);
});

test("/world lists accepted definitions, read-only", async () => {
  const server = fakeServer({
    definitions: [
      { name: "invoice-total", doc: "Sum of line items\nplus tax", params: ["items", "rate"], effect: "pure", version: 2 },
      { name: "record-sale!", doc: "Adds a sale", params: ["region", "amount"], effect: "writes_state", version: 1 },
      { name: "old-thing", doc: "gone", params: [], effect: "pure", version: 1, status: "retired" },
    ],
    pending_review: 2,
  });
  const settings = worldSettings(CREDENTIALS);
  const text = await worldCommand({ settings, fetch: server.fetch });
  assert.equal(text, [
    "2 accepted definition(s):",
    "invoice-total(items rate) [pure, v2] - Sum of line items plus tax",
    "record-sale!(region amount) [writes_state, v1] - Adds a sale",
    "(2 awaiting review)",
  ].join("\n"));
  assert.equal(server.requests.length, 1);
  assert.equal(server.requests[0].method, "GET");
  assert.equal(server.requests[0].url, "http://127.0.0.1:3847/api/company/companies/c-1/world");
  assert.equal(server.requests[0].headers.authorization, "Bearer bearer-secret");
  assert.equal(formatWorld({ definitions: [], pending_review: 0 }), "No accepted definitions yet.");
});

test("/world explains a missing configuration and survives a failing server", async () => {
  const unconfigured = await worldCommand({ settings: worldSettings({}) });
  assert.match(unconfigured, /not configured; set HSM_COMPANY_ID, HSM_PRINCIPAL_TOKEN, HSM_COMPANY_API_BEARER_TOKEN/);
  const server = fakeServer();
  server.fail = new TypeError("fetch failed");
  const text = await worldCommand({ settings: worldSettings(CREDENTIALS), fetch: server.fetch });
  assert.equal(text, "world: unavailable (fetch failed)");
  assert.doesNotMatch(text, /secret/);
});


test("paginated catch-up survives restart and backwards timestamps without losing more than 500 events", async (t) => {
  const path = await tempPath(t);
  let memory = Memory.open(path, { summarize: async () => "summary" });
  t.after(() => memory.close());
  const events = Array.from({ length: 603 }, (_, index) => ev(`burst-${index}`, "repair_closed", "f", {
    created_at: "2026-10-01T10:00:00Z", payload: { episode_id: `episode-${index}` },
  })).reverse();
  const server = fakeServer({ events });
  const config = worldSettings(CREDENTIALS).config;
  assert.equal(await createWorldSync({ memory, config, fetch: server.fetch })(), true);
  assert.equal(memory.count, 603);
  assert.equal(memory.worldCursor, 603);
  await memory.close();
  memory = Memory.open(path, { summarize: async () => "summary" });
  server.events.unshift(ev("late-commit", "accepted", "f", { created_at: "2020-01-01T00:00:00Z" }));
  const sync = createWorldSync({ memory, config, fetch: server.fetch });
  assert.deepEqual(await Promise.all([sync(), sync()]), [true, true]);
  assert.equal(memory.count, 604);
  assert.equal(memory.worldCursor, 604);
  assert.match(lines(memory).at(-1), /accepted f/);
});

test("a retention gap keeps the cursor and memory unchanged", async (t) => {
  const memory = await openMemory(t);
  const warnings = [];
  const sync = createWorldSync({ memory, config: worldSettings(CREDENTIALS).config,
    fetch: async () => ({ ok: true, json: async () => ({ entries: [ev("lost", "accepted", "f")], cursor: 99, has_more: false, gap: true }) }),
    warn: message => warnings.push(message),
  });
  assert.equal(await sync(), false);
  assert.equal(memory.worldCursor, 0);
  assert.equal(memory.count, 0);
  assert.match(warnings[0], /retention gap/);
});

test("page append failure atomically rolls back both messages and cursor", async (t) => {
  const memory = await openMemory(t);
  assert.throws(() => memory.appendWorldPage([
    { kind: "world", text: "first", key: "world:first" },
    { kind: "world", text: "invalid date", key: "world:second", date: new Date(NaN) },
  ], 2), /Invalid time/);
  assert.equal(memory.count, 0);
  assert.equal(memory.worldCursor, 0);
  assert.equal(memory.appendWorldPage([{ kind: "world", text: "first", key: "world:first" }], 1).length, 1);
});
