// `tui.reactions`, through a real chat.

import test from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { lab } from "./chat-bench.mjs";

const PROMPT = "› ";

async function chat(t, reactions) {
  const l = await lab(t, [{ calls: [["react", { emoji: "🎉" }]] }, { say: "done" }]);
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify({ tui: { reactions } }));
  const r = await l.type([
    [PROMPT, "it works\r"],
    ["done", "\x04", 1.2],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  const offered = l.asked[0].body.tools.some((x) => x.function.name === "react");
  return { offered, out: r.out, result: l.asked[1].body.messages.at(-1).content };
}

test("with tui.reactions on the model can put an emoji under the message", async (t) => {
  const got = await chat(t, true);
  assert.ok(got.offered);
  assert.match(got.out, /K {2}🎉\r\n/);
  assert.doesNotMatch(got.out, /● react/);
  assert.equal(got.result, "shown");
});

test("with it off the tool is not there", async (t) => {
  const got = await chat(t, false);
  assert.ok(!got.offered);
  assert.match(got.result, /there is no tool react|Failed/);
});
