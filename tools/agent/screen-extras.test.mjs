// The looks of the working line and the status line, through a real terminal.

import test from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { lab } from "./chat-bench.mjs";

const PROMPT = "› ";
const ESC = String.fromCharCode(27);

async function chat(t, config, env = {}, say = "one two", args = []) {
  const l = await lab(t, [{ say, later: [], wait: 1 }]);
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(config));
  const r = await l.type(
    [
      [PROMPT, "go\r"],
      ["tokens", "\x04", 0.5],
    ],
    env,
    ...args,
  );
  assert.equal(r.code, 0, r.err + r.out);
  return r.out;
}

test("titleSpinner turns in the title while the model works", async (t) => {
  // The title carries the state only where Program Status is not read.
  const env = { TERN_PANE: undefined, TERM_PROGRAM: "other" };
  const out = await chat(t, { tui: { titleSpinner: "line" } }, env);
  assert.match(out, /\x1b\]2;[|\/\\-] Agent\x1b\\/);
  assert.doesNotMatch(await chat(t, {}, env), /\x1b\]2;[|\/\\-] Agent/);
});

test("shimmer brightens a stretch of the working line", async (t) => {
  const out = await chat(t, { display: { shimmer: "kitt" } });
  assert.match(out, /\x1b\[22m\x1b\[1m.{1,12}\x1b\[22m\x1b\[2m/);
  // The default is classic. Exercise the explicit opt-out separately.
  assert.match(await chat(t, {}), /\x1b\[22m\x1b\[1m.{1,12}\x1b\[22m\x1b\[2m/);
  assert.doesNotMatch(await chat(t, { display: { shimmer: "disabled" } }), /\x1b\[22m\x1b\[1m/);
});

test("contextLine fills the gap, transparent false puts a background behind", async (t) => {
  const out = await chat(t, { statusLine: { contextLine: "embedded", transparent: false } });
  assert.match(out, /─{4,}/);
  assert.ok(out.includes(`${ESC}[48;5;236m`), "no background in the first");
  const percentage = await chat(t, { statusLine: { contextLine: "percentage" } });
  assert.match(percentage, / {3,}\d+% {3,}/);
  assert.ok(
    !percentage.includes("48;5;236"),
    JSON.stringify(percentage.split("48;5;236")[0].slice(-300)),
  );
});

test("compactThinkingLevel says the level with a sign", async (t) => {
  const out = await chat(t, {
    chat: { think: "high" },
    statusLine: { compactThinkingLevel: true },
  });
  assert.match(out, /m ◕/);
  assert.doesNotMatch(out, /\(high\)/);
});

test("tight takes away the space at the left edge", async (t) => {
  const out = await chat(t, { tui: { tight: true } });
  assert.match(out, /\r\none two\r\n/);
  assert.match(await chat(t, {}), /\r\n {2}one two\r\n/);
});
