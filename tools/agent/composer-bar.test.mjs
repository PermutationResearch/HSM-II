// The report a terminal draws its composer bar from, through a real terminal.

import test from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { lab } from "./chat-bench.mjs";

const PROMPT = "› ";
const bars = (out) =>
  [...out.matchAll(/\]7501;state=idle:id=composer:bar=([A-Za-z0-9+/=]+)/g)].map((m) =>
    Buffer.from(m[1], "base64")
      .toString()
      .split("\n")
      .map((line) => line.split("\t")),
  );

async function bar(t, config) {
  const l = await lab(t, [{ say: "one" }]);
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(config));
  const r = await l.type(
    [
      [PROMPT, "go\r"],
      ["tokens", "\x04", 0.8],
    ],
    { TERM_PROGRAM: "BloodTerminal" },
  );
  assert.equal(r.code, 0, r.err + r.out);
  return { bars: bars(r.out), out: r.out };
}

test("the bar says model, folder and branch, sent again only when it changes", async (t) => {
  const r = await bar(t, {});
  assert.ok(r.bars.length >= 1, r.out);
  const last = Object.fromEntries(r.bars.at(-1));
  assert.equal(last.model, "m");
  assert.equal(last.path, "src");
  assert.match(last.git, /^main/);
  assert.equal(last.provider, undefined);
  assert.equal(new Set(r.bars.map((b) => JSON.stringify(b))).size, r.bars.length);
});

test("composer.bar picks and orders, and composer.providerIcon leads with the provider", async (t) => {
  const r = await bar(t, { composer: { bar: ["cost", "context_pct", "git"], providerIcon: true } });
  const names = r.bars.at(-1).map((l) => l[0]);
  assert.equal(names[0], "provider");
  assert.equal(names[1], "model");
  assert.ok(names.indexOf("git") < names.indexOf("context_pct"), names.join());
  assert.ok(!names.includes("path"), names.join());
});

test("another terminal is sent no bar", async (t) => {
  const l = await lab(t, []);
  const r = await l.type([[PROMPT, "\x04"]], { TERM_PROGRAM: "other", TERN_PANE: "1" });
  assert.equal(r.code, 0, r.err + r.out);
  assert.doesNotMatch(r.out, /id=composer/);
});
