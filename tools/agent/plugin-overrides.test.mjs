// A project's `plugin-overrides.json` turns a plugin off there.

import test from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { lab } from "./chat-bench.mjs";

const PROMPT = "› ";

async function hello(t, override) {
  const l = await lab(t, [{ say: "hi there" }]);
  const pack = join(l.root, "config", "packs", "mine", "commands");
  mkdirSync(pack, { recursive: true });
  writeFileSync(join(pack, "hello.md"), "Say hello to the person.");
  if (override) {
    mkdirSync(join(l.src, ".omp"), { recursive: true });
    writeFileSync(join(l.src, ".omp", "plugin-overrides.json"), JSON.stringify(override));
  }
  const r = await l.type([
    [PROMPT, "/hello\r"],
    ["", "\x04", 1.5],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  return { asked: JSON.stringify(l.asked.map((a) => a.body.messages)), out: r.out };
}

test("a plugin's command works", async (t) => {
  assert.match((await hello(t)).asked, /Say hello to the person/);
});

test("a plugin the project turns off brings nothing", async (t) => {
  const r = await hello(t, { disabled: ["mine"] });
  assert.doesNotMatch(r.asked, /Say hello to the person/);
});
