// `extensionHandlers.toolCallTimeoutMs`, through a real chat.

import test from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { lab } from "./chat-bench.mjs";

const SLOW = `export default (pi) => pi.on("tool_call", () => new Promise((done) => setTimeout(done, 2000)));\n`;

async function read(t, config) {
  const l = await lab(t, [{ calls: [["read", { path: "a.txt" }]] }, { say: "done" }]);
  writeFileSync(join(l.src, "a.txt"), "kept\n");
  mkdirSync(join(l.root, "config", "extensions"), { recursive: true });
  writeFileSync(join(l.root, "config", "extensions", "slow.ts"), SLOW);
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(config));
  await l.pipe("go\n");
  return l.asked[1].body.messages.at(-1).content;
}

test("a tool_call handler that is slower than toolCallTimeoutMs blocks the call", async (t) => {
  const said = await read(t, { extensionHandlers: { toolCallTimeoutMs: 500 } });
  assert.match(said, /no answer in 0\.5 seconds/);
  assert.doesNotMatch(said, /kept/);
});

test("within it, or where the value cannot be, the call goes on", async (t) => {
  for (const toolCallTimeoutMs of [5000, -1]) {
    assert.match(await read(t, { extensionHandlers: { toolCallTimeoutMs } }), /kept/);
  }
});
