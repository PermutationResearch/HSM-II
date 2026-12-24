// `display.stepSummaries`, through a real chat.

import test from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { lab } from "./chat-bench.mjs";

test("display.stepSummaries captions a step that called tools", async (t) => {
  const l = await lab(t, [
    { calls: [["read", { path: "a.txt" }]] },
    { say: "Read the note." },
    { say: "done" },
  ]);
  writeFileSync(join(l.src, "a.txt"), "kept\n");
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(
    join(l.root, "config", "config.json"),
    JSON.stringify({ display: { stepSummaries: true } }),
  );
  const r = await l.pipe("go\n");
  assert.match(l.asked[1].body.messages.at(-1).content, /caption only[^]*read[^]*kept/);
  assert.match(r.out, /◇ Read the note\./);
});
