// Exercise the actual RPC subprocess against a disposable local model.
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { lab } from "./chat-bench.mjs";
import { rpc } from "./rpc-client.mjs";

test("state follows input settings and stats distinguish context from accumulated tokens", async (t) => {
  const l = await lab(t, [{ say: "one" }, { say: "two", cached: 10 }]);
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(
    join(l.env.AGENT_CONFIG, "config.json"),
    JSON.stringify({
      input: { continueShortcuts: ["again"] },
    }),
  );
  const c = rpc(t, l);
  await c.wait((f) => f.type === "ready");
  const state = await c.data("get_state");
  assert.equal(state.loop, null);
  assert.deepEqual(state.continueShortcuts, ["again"]);
  const first = await c.data("get_session_stats");
  assert.equal(first.premiumRequests, 0);
  assert.deepEqual(first.contextUsage, state.contextUsage);
  await c.prompt("first message");
  await c.prompt("second message");
  // Ask stats first. A stale get_state cache should never be required.
  const stats = await c.data("get_session_stats");
  assert.deepEqual(stats.tokens, {
    input: 130,
    output: 14,
    cacheRead: 70,
    cacheWrite: 0,
    total: 214,
  });
  assert.equal(stats.contextUsage.tokens, 107);
  assert.deepEqual(stats.contextUsage, (await c.data("get_state")).contextUsage);
  assert.equal(await c.close(), 0, c.errors());
});

test("open_session restores the latest nonempty thread, its tasks and its accounting", async (t) => {
  const l = await lab(t, [{ say: "remembered" }]);
  const c = rpc(t, l);
  await c.wait((f) => f.type === "ready");
  assert.equal((await c.call("open_session")).success, false);
  const sessionDir = join(l.root, "thread");
  const a = await c.data("open_session", { sessionDir });
  assert.equal(dirname(dirname(a.sessionFile)), sessionDir);
  assert.equal((await c.data("open_session", { sessionDir })).sessionId, a.sessionId);
  await c.prompt("first thread");
  const phases = [{ name: "Project", tasks: [{ content: "read", status: "pending" }] }];
  assert.deepEqual((await c.data("set_todos", { phases })).todoPhases, phases);
  assert.deepEqual((await c.data("get_state")).todoPhases, phases);
  const beforeMove = c.frames.length;
  await c.data("open_session", { sessionDir: join(l.root, "other") });
  assert.deepEqual((await c.wait((f) => f.type === "todo_updated", beforeMove)).phases, []);
  assert.equal((await c.data("get_session_stats")).tokens.total, 0);
  const broken = join(sessionDir, "chat-z");
  mkdirSync(broken);
  writeFileSync(join(broken, "chat.json"), "incomplete");
  writeFileSync(join(broken, "turns.jsonl"), "{}\n");
  writeFileSync(join(dirname(a.sessionFile), "tokens"), "100 7 60 0 4 0 1.25");
  const beforeResume = c.frames.length;
  const reopened = await c.data("open_session", { sessionDir });
  assert.equal(reopened.resumed, true);
  assert.equal(reopened.sessionId, a.sessionId);
  assert.equal(reopened.sessionFile, a.sessionFile);
  assert.deepEqual((await c.wait((f) => f.type === "todo_updated", beforeResume)).phases, phases);
  assert.deepEqual((await c.data("get_state")).todoPhases, phases);
  const stats = await c.data("get_session_stats");
  assert.equal(stats.premiumRequests, 1.25);
  assert.equal(stats.tokens.input, 36);
  assert.equal(stats.tokens.cacheWrite, 4);
  assert.equal((await c.data("get_last_assistant_text")).text, "remembered");
  assert.equal((await c.call("switch_session", { sessionId: "chat-z" })).success, false);
  assert.equal((await c.data("get_state")).sessionId, a.sessionId);
  assert.equal(await c.close(), 0, c.errors());
});

test("reattaching does not abort a live prompt or forward queued images to another session", async (t) => {
  let release;
  const gate = new Promise((resolve) => {
    release = resolve;
  });
  t.after(() => release());
  const l = await lab(t, [{ say: "first", meanwhile: () => gate }]);
  const c = rpc(t, l);
  await c.wait((f) => f.type === "ready");
  const sessionDir = join(l.root, "active");
  const a = await c.data("open_session", { sessionDir });
  const run = await c.call("prompt", { message: "keep running" });
  const images = [{ type: "image", mimeType: "image/png", data: "Zml4dHVyZQ==" }];
  await c.data("follow_up", { images });
  const again = await c.data("open_session", { sessionDir });
  assert.equal(again.sessionId, a.sessionId);
  const state = await c.data("get_state");
  assert.equal(state.isStreaming, true);
  assert.deepEqual(state.queuedMessages.followUp, ["[Image]"]);
  assert.equal((await c.call("new_session")).code, "session_busy");
  const restored = await c.data("abort_and_restore_queue");
  assert.deepEqual(restored.followUp, [{ text: "", images }]);
  release();
  assert.equal(
    (await c.wait((f) => f.type === "prompt_result" && f.id === run.id)).status,
    "aborted",
  );
  assert.equal(await c.close(), 0, c.errors());
});

test("pipelined requests across startup and two child changes each resolve in the right thread", async (t) => {
  const l = await lab(t, []);
  const c = rpc(t, l);
  const sessionDir = join(l.root, "pipeline");
  const requests = [
    { id: "first", type: "get_state" },
    { id: "open", type: "open_session", sessionDir },
    { id: "inside", type: "get_state" },
    { id: "new", type: "new_session" },
    { id: "last", type: "get_state" },
  ];
  // A single write before ready exercises the real wire framing.
  c.send(requests.map((req) => JSON.stringify(req)).join("\n"));
  const results = await Promise.all(
    requests.map(({ id }) => c.wait((f) => f.type === "response" && f.id === id)),
  );
  for (const r of results) assert.equal(r.success, true, r.error);
  const [first, open, inside, , last] = results.map((r) => r.data);
  assert.equal(first.model.id, "m");
  assert.ok(first.sessionId);
  assert.notEqual(first.sessionId, open.sessionId);
  assert.equal(open.sessionId, inside.sessionId);
  assert.equal(dirname(dirname(inside.sessionFile)), sessionDir);
  assert.notEqual(last.sessionId, inside.sessionId);
  assert.equal(await c.close(), 0, c.errors());
  assert.deepEqual(
    c.frames.filter((f) => f.type === "response").map((f) => f.id),
    requests.map((r) => r.id),
  );
  assert.deepEqual(l.asked, []);
});
