// omp's theme files colour the chat as they are, through a real terminal.

import test from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { lab } from "./chat-bench.mjs";

const PROMPT = "› ";
const ESC = String.fromCharCode(27);
const THEME = {
  name: "mine",
  vars: { sky: "#7aa2f7" },
  colors: { accent: "sky", error: "#f7768e", success: 114, dim: 240, mdCode: "sky" },
};

async function said(t, env) {
  const l = await lab(t, [{ say: "see `code` here" }]);
  mkdirSync(join(l.root, "config", "themes"), { recursive: true });
  writeFileSync(join(l.root, "config", "themes", "mine.json"), JSON.stringify(THEME));
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify({ theme: { dark: "mine" } }));
  const r = await l.type(
    [
      [PROMPT, "go\r"],
      ["tokens", "\x04", 0.8],
    ],
    env,
  );
  assert.equal(r.code, 0, r.err + r.out);
  return r.out;
}

test("a theme file's colours are used, in 24 bits where the terminal has them", async (t) => {
  const out = await said(t, { COLORTERM: "truecolor", COLORFGBG: "15;0" });
  assert.ok(out.includes(ESC + "[38;2;122;162;247mcode"), out);
});

test("without 24 bits the nearest of the 256 colours is used", async (t) => {
  const out = await said(t, { COLORTERM: "", COLORFGBG: "15;0" });
  assert.ok(out.includes(ESC + "[38;5;111mcode"), out);
});

test("theme.light is used where the terminal says its background is light", async (t) => {
  const l = await lab(t, [{ say: "see `code` here" }]);
  mkdirSync(join(l.root, "config", "themes"), { recursive: true });
  writeFileSync(join(l.root, "config", "themes", "mine.json"), JSON.stringify(THEME));
  writeFileSync(
    join(l.root, "config", "config.json"),
    JSON.stringify({ theme: { light: "mine" } }),
  );
  const r = await l.type(
    [
      [PROMPT, "go\r"],
      ["tokens", "\x04", 0.8],
    ],
    { COLORTERM: "truecolor", COLORFGBG: "0;15" },
  );
  assert.equal(r.code, 0, r.err + r.out);
  assert.ok(r.out.includes(ESC + "[38;2;122;162;247mcode"), r.out);
});
