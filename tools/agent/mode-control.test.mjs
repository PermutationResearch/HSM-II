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
