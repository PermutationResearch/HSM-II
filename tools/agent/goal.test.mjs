// The finer rules of omp's goals, in the chat and over RPC.
import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { lab } from "./chat-bench.mjs";
import { rpc } from "./rpc-client.mjs";

/** A lab whose goals go on by themselves in `modes`. */
async function set(t, steps, modes = ["interactive", "rpc"]) {
  const l = await lab(t, steps);
  mkdirSync(join(l.root, "config"), { recursive: true });
  const config = { goal: { continuation_modes: modes } };
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(config));
  return l;
}
const hold = () => {
  let release;
  const gate = new Promise((done) => (release = done));
  return { release, meanwhile: () => gate };
};
const work = { calls: [["bash", { command: "true" }]] };
const tools = (asked) => asked.body.tools.map((x) => x.function.name);
const said = (asked) => asked.body.messages.at(-1).content;
const until = async (want) => {
  for (let k = 0; k < 200; k += 1) {
    const got = await want();
    if (got) return got;
    await new Promise((r) => setTimeout(r, 50));
  }
  return assert.fail(`never: ${want}`);
};
async function host(t, l, ...args) {
  const c = rpc(t, l, args);
  await c.wait((f) => f.type === "ready");
  c.goal = async () => (await c.data("goal", { op: "get" })).goal;
  return c;
}

test("a goal and plan mode, or a chat without tools, keep each other out", async (t) => {
  const l = await set(t, [{ say: "a start" }], []);
  let r = await l.pipe("/plan\n/goal paint\n/guided-goal\n");
  assert.equal(r.out.match(/there is no goal in plan mode/gu)?.length, 2, r.out);
  r = await l.pipe("/goal paint\n/guided-goal\n", "--no-tools");
  assert.equal(r.out.match(/a goal needs tools/gu)?.length, 2, r.out);
  assert.equal(l.asked.length, 0);
  r = await l.pipe("/goal paint\n/plan\n/plan-go x\n");
  assert.equal(r.out.match(/plan mode is refused while a goal is set/gu)?.length, 2, r.out);
  assert.equal(l.asked.length, 1);
});

test("over RPC a goal is created only where there is none and it can be worked at", async (t) => {
  const l = await set(t, [], []);
  const create = { op: "create", objective: "paint" };
  const c = await host(t, l);
  await c.data("prompt", { message: "/plan" });
  assert.match((await c.call("goal", create)).error, /plan mode/u);
  assert.equal((await c.call("goal", { op: "resume" })).success, false);
  await c.data("new_session");
  const from = c.frames.length;
  assert.equal((await c.data("goal", create)).goal.status, "active");
  await c.wait((f) => f.type === "session_settled", from);
  assert.match((await c.call("goal", create)).error, /there is a goal already/u);
  await c.data("goal", { op: "pause" });
  await until(async () => (await c.goal()).status === "paused");
  assert.match((await c.call("goal", create)).error, /there is a goal already/u);
  assert.equal(await c.close(), 0, c.errors());
  const none = await host(t, l, "--no-tools");
  assert.match((await none.call("goal", create)).error, /a goal needs tools/u);
  assert.equal(await none.close(), 0, none.errors());
});

test("a goal turn without a tool ends the going on, until the person asks again", async (t) => {
  const l = await set(t, [
    { say: "started" },
    work,
    { say: "worked" },
    { say: "only talk" },
    { say: "hi" },
    { say: "talk again" },
  ]);
  const r = await l.pipe("/goal paint\nhello\n");
  assert.equal(l.asked.length, 6, `${l.asked.map(said).join("\n---\n")}\n${r.out}`);
  assert.equal(said(l.asked[4]), "hello");
  for (const k of [1, 3, 5]) assert.match(said(l.asked[k]), /not said GOAL REACHED/u);
});

test("abort pauses the goal it interrupts, and a later prompt does not take it up", async (t) => {
  const slow = hold();
  const l = await set(t, [{ say: "a start" }, { ...slow, ...work }]);
  const c = await host(t, l);
  await c.data("goal", { op: "create", objective: "paint" });
  await until(() => l.asked.length === 2);
  const aborted = c.data("abort");
  slow.release();
  await aborted;
  assert.equal((await c.goal()).status, "paused");
  const before = l.asked.length;
  await c.prompt("hello");
  await c.wait((f) => f.type === "session_settled");
  assert.equal(l.asked.length, before + 1);
  assert.equal(await c.close(), 0, c.errors());
});

test("Escape and Ctrl-C in the chat pause the goal they interrupt", async (t) => {
  for (const key of ["\x1b", "\x03"]) {
    const l = await set(t, [{ say: "ONE-ANSWER\n\n", later: ["…"], wait: 6000 }]);
    const r = await l.type([
      ["› ", "/goal paint\r"],
      ["ONE-ANSWER", key, 0.5],
      ["goal paused", "/goal show\r", 0.5],
      ["(paused)", "\x04"],
    ]);
    assert.match(r.out, /goal \(paused\): paint/u, r.err);
    assert.equal(l.asked.length, 1);
  }
});

test("a goal found when the program starts waits; other chats keep their own", async (t) => {
  const l = await set(t, [{ say: "a start" }, { say: "noted" }], []);
  await l.pipe("/goal paint\n");
  const first = l.state()[0];
  let r = await l.pipe("/goal show\n/resume\n", "--resume", first);
  assert.match(r.out, /goal \(paused\): paint/u);
  r = await l.pipe("/goal resume\n", "--resume", first);
  r = await l.pipe(`/goal show\n/resume ${first}\n/goal show\n/new\n/goal show\n`);
  assert.match(r.out, /no goal[^]*goal \(paused\): paint|no goal[^]*goal: paint[^]*no goal/u);
  r = await l.pipe("/goal set sweep\n/fork\n/goal show\n/goal drop\n");
  assert.match(r.out, /goal: sweep/u);
});

test("a goal turn that is coming counts as busy over RPC", async (t) => {
  const slow = hold();
  const l = await set(t, [{ say: "a start" }, { ...slow, ...work }, { say: "GOAL REACHED" }]);
  const c = await host(t, l);
  await c.data("goal", { op: "create", objective: "paint" });
  await until(() => l.asked.length === 2);
  const state = await c.data("get_state");
  assert.equal(state.isSettled, false);
  assert.ok(!c.frames.some((f) => f.type === "session_settled"));
  const results = c.frames.filter((f) => f.type === "prompt_result");
  assert.ok(results.every((f) => f.sessionSettled === false));
  slow.release();
  await c.wait((f) => f.type === "session_settled");
  assert.equal(c.frames.filter((f) => f.type === "session_settled").length, 1);
  assert.equal(await c.goal(), null);
  assert.equal(await c.close(), 0, c.errors());
});

test("every change of a goal is an event, those of the model's goal tool too", async (t) => {
  const call = (args) => ({ calls: [["goal", args]] });
  const l = await set(t, [
    { say: "plain" },
    call({ op: "create", objective: "paint", token_budget: 5000 }),
    { say: "set" },
    call({ op: "complete" }),
    { say: "done" },
    { say: "after" },
  ]);
  const c = await host(t, l);
  await c.prompt("hello");
  assert.ok(!tools(l.asked[0]).includes("goal"));
  await c.prompt("/guided-goal a fence");
  await c.wait((f) => f.type === "session_settled" && l.asked.length === 5);
  assert.ok(tools(l.asked[1]).includes("goal"));
  const seen = () => c.frames.filter((f) => f.type === "goal_updated").map((f) => f.goal);
  assert.deepEqual(seen(), [
    { objective: "paint", status: "active", tokenBudget: 5000, tokensUsed: 0 },
    null,
  ]);
  await c.prompt("and now?");
  assert.ok(!tools(l.asked[5]).includes("goal"));
  assert.equal(await c.close(), 0, c.errors());
});

test("the host's own changes of a goal are events with the tokens and the budget", async (t) => {
  const l = await set(t, [{ say: "a start" }], []);
  const c = await host(t, l);
  await c.data("goal", { op: "create", objective: "paint" });
  await c.wait((f) => f.type === "session_settled");
  await c.data("goal", { op: "pause" });
  await c.data("prompt", { message: "/goal budget 100000" });
  await c.data("goal", { op: "drop" });
  await until(async () => (await c.goal()) === null);
  const events = c.frames.filter((f) => f.type === "goal_updated");
  for (const e of events)
    assert.deepEqual(e.state, e.goal && { enabled: e.goal.status === "active", goal: e.goal });
  const got = await c.data("goal", { op: "get" });
  assert.deepEqual(got, { goal: null, state: null });
  const seen = events.map((f) => f.goal);
  assert.deepEqual(
    seen.map((g) => g && [g.status, g.tokenBudget, typeof g.tokensUsed]),
    [
      ["active", undefined, "number"],
      ["paused", undefined, "number"],
      ["paused", 100000, "number"],
      null,
    ],
  );
  assert.equal(await c.close(), 0, c.errors());
});

test("a chat gone to with an active goal takes it up at once", async (t) => {
  const steps = [{ say: "a start" }, { say: "only talk" }, { say: "on again" }];
  const l = await set(t, steps);
  await l.pipe("/goal paint\n/fork\n");
  assert.equal(l.asked.length, 3);
  assert.match(said(l.asked[2]), /Go on toward the goal/u);
});

test("over RPC too, and it is not settled before that turn has ended", async (t) => {
  const slow = hold();
  const l = await set(t, [{ say: "a start" }, { say: "only talk" }, { ...slow, say: "on" }]);
  const c = await host(t, l);
  await c.data("goal", { op: "create", objective: "paint" });
  await c.wait((f) => f.type === "session_settled");
  const { sessionId } = await c.data("get_state");
  await c.data("new_session");
  assert.equal(await c.goal(), null);
  const from = c.frames.length;
  await c.data("switch_session", { sessionId });
  await until(() => l.asked.length === 3);
  assert.match(said(l.asked[2]), /Go on toward the goal/u);
  assert.equal((await c.data("get_state")).isSettled, false);
  assert.ok(!c.frames.slice(from).some((f) => f.type === "session_settled"));
  slow.release();
  await c.wait((f) => f.type === "session_settled", from);
  assert.equal(await c.close(), 0, c.errors());
});
