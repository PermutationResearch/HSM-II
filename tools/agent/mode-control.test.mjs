// `ctx.sessionModes` and `extensionHandlers.modeControl`, through a real chat.

import test from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { lab } from "./chat-bench.mjs";

const PROMPT = "› ";

async function mission(t, config) {
  const l = await lab(t, []);
  const out = join(l.root, "seen");
  mkdirSync(join(l.root, "config", "extensions"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(config));
  writeFileSync(
    join(l.root, "config", "extensions", "mission.ts"),
    `import { appendFileSync } from "node:fs";
export default (pi) => pi.registerCommand("mission", {
  handler: async (args, ctx) => {
    const before = ctx.sessionModes.getState().plan;
    const got = await ctx.sessionModes.set({ mode: "plan", action: args || "enter" });
    appendFileSync(${JSON.stringify(out)}, JSON.stringify([before, got.ok, got.code ?? got.changed]) + "\\n");
  },
});\n`,
  );
  const r = await l.type([
    [PROMPT, "/mission\r"],
    ["", "/mission\r", 1.5],
    ["", "/mission exit\r", 1.5],
    ["", "/mission\r", 1.5],
    ["", "\x04", 1.5],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  return readFileSync(out, "utf8").trim().split("\n").map(JSON.parse);
}

test("an extension enters and leaves plan mode", async (t) => {
  assert.deepEqual(await mission(t, {}), [
    ["inactive", true, true],
    ["active", true, false],
    ["active", true, true],
    ["inactive", true, true],
  ]);
});

test("with extensionHandlers.modeControl off it is refused", async (t) => {
  const seen = await mission(t, { extensionHandlers: { modeControl: false } });
  assert.deepEqual(seen[0], ["inactive", false, "disabled"]);
});

async function modes(t, replies, steps) {
  const l = await lab(t, replies);
  mkdirSync(join(l.root, "config", "extensions"), { recursive: true });
  writeFileSync(
    join(l.root, "config", "extensions", "mode.ts"),
    `export default (pi) => pi.registerCommand("mode", {
  handler: async (args, ctx) => {
    const got = await ctx.sessionModes.set(JSON.parse(args));
    ctx.ui.notify("mode " + (got.code ?? got.changed) + " " + ctx.sessionModes.getState().goal);
  },
});\n`,
  );
  const r = await l.type([...steps, ["", "\x04", 2]]);
  assert.equal(r.code, 0, r.err + r.out);
  return { asked: l.asked, out: r.out };
}

test("a goal with a budget stops when it is spent, and can be paused", async (t) => {
  const goal = { mode: "goal", action: "enter", objective: "tidy up", tokenBudget: 1 };
  const r = await modes(
    t,
    [{ say: "a start" }],
    [
      [PROMPT, `/mode ${JSON.stringify(goal)}\r`],
      ["", `/mode ${JSON.stringify({ mode: "goal", action: "pause" })}\r`, 1.5],
      ["", `/mode ${JSON.stringify({ mode: "goal", action: "resume" })}\r`, 1.5],
      ["", "hello\r", 1.5],
      ["", "/goal show\r", 2],
    ],
  );
  assert.equal(r.asked.length, 1, r.out);
  assert.match(r.out, /budget of 1 tokens is spent/);
  assert.match(r.out, /mode true paused[^]*mode true active/);
  // Spent, it waits, as a paused one does.
  assert.match(r.out, /goal \(paused\): tidy up · \d+ tokens of 1/);
});

test("a loop begun without a question repeats the next one typed", async (t) => {
  const r = await modes(
    t,
    [{ say: "one" }, { say: "two" }, { say: "three" }],
    [
      [PROMPT, `/mode ${JSON.stringify({ mode: "loop", action: "enter", limit: 2 })}\r`],
      ["", "again please\r", 1.5],
    ],
  );
  assert.equal(r.asked.length, 3, r.out);
});

test("a loop takes a condition in omp's shape, and ends as its command says", async (t) => {
  const enter = (condition) =>
    `/mode ${JSON.stringify({ mode: "loop", action: "enter", prompt: "again", limit: 3, condition })}\r`;
  // omp refuses a condition without a command and a boolean `until`.
  const bad = await modes(t, [{ say: "one" }], [[PROMPT, enter({ command: "true" })]]);
  assert.match(bad.out, /mode invalid_request/);
  assert.equal(bad.asked.length, 0, bad.out);
  // `while` a command that fails: nothing is repeated.
  const none = await modes(
    t,
    [{ say: "one" }],
    [
      [PROMPT, enter({ command: "false", until: false })],
      ["", "hello\r", 1.5],
    ],
  );
  assert.match(none.out, /mode true/);
  assert.equal(none.asked.length, 1, none.out);
});
