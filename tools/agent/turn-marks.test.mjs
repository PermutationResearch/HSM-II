// Escape during an answer, the usage line and the marks around a turn, and
// Vim's settings, through a real terminal.

import test from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { lab } from "./chat-bench.mjs";

const PROMPT = "› ";
const ESC = String.fromCharCode(27);
const config = (l, value) => {
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(value));
};
const SLOW = { say: "started\n\n", later: ["never"], wait: 6000 };

test("Escape stops an answer as Ctrl-C does", async (t) => {
  const l = await lab(t, [SLOW]);
  const r = await l.type([
    [PROMPT, "go\r"],
    ["started", ESC, 0.8],
    ["stopped", "\x04", 0.8],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.doesNotMatch(r.out, /never/);
});

test("input.confirmInterrupt asks for a second Escape", async (t) => {
  const l = await lab(t, [SLOW]);
  config(l, { input: { confirmInterrupt: true } });
  const r = await l.type([
    [PROMPT, "go\r"],
    ["started", ESC, 0.8],
    ["Esc again stops", ESC, 0.8],
    ["stopped", "\x04", 0.8],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
});

test("display.usage picks what stands under an answer, or nothing", async (t) => {
  const picked = await lab(t, [{ say: "one" }]);
  config(picked, { display: { usage: { items: ["turn.tokens"] } } });
  const r = await picked.type([
    [PROMPT, "go\r"],
    [" out", "\x04", 0.8],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(r.out, /100 tokens in \(60 cached\), 7 out/);
  assert.doesNotMatch(r.out, /\ds · 100 tokens/);

  const none = await lab(t, [{ say: "one" }]);
  config(none, { display: { usage: { enabled: false } } });
  const s = await none.type([
    [PROMPT, "go\r"],
    ["one", "\x04", 1.2],
  ]);
  assert.equal(s.code, 0, s.err + s.out);
  assert.doesNotMatch(s.out, /tokens in/);
});

test("display.requestStatusDelaySeconds says that the provider has not answered", async (t) => {
  const l = await lab(t, [{ say: "", later: ["late answer"], wait: 3000 }]);
  config(l, { display: { requestStatusDelaySeconds: 1 } });
  const r = await l.type([
    [PROMPT, "go\r"],
    ["tokens", "\x04", 0.8],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(r.out, /no answer from the provider yet/);
});

test("tui.vimStartMode starts in normal mode, and the command begun is shown", async (t) => {
  const l = await lab(t, []);
  config(l, { chat: { vim: true }, tui: { vimStartMode: "normal" } });
  const r = await l.type([
    ["NORMAL", "d"],
    ["NORMAL d", "d", 0.3],
    ["", "\x04", 0.8],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
});

test("tui.vimYankToClipboard copies what Vim yanks", async (t) => {
  const l = await lab(t, []);
  config(l, { chat: { vim: true }, tui: { vimYankToClipboard: true } });
  const r = await l.type([
    [PROMPT, "word"],
    ["word", ESC, 0.3],
    ["NORMAL", "yy", 0.3],
    ["copied", "A\x15", 0.5],
    ["", "\x04", 0.8],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.ok(r.out.includes(ESC + "]52;c;" + Buffer.from("word\n").toString("base64")));
});

test("display.toolActivity hidden shows no card of a call", async (t) => {
  const l = await lab(t, [
    { calls: [["bash", { command: "echo marker$((1+1))" }]] },
    { say: "done" },
  ]);
  config(l, { display: { toolActivity: "hidden" } });
  const r = await l.type([
    [PROMPT, "go\r"],
    ["tokens", "\x04", 0.8],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.doesNotMatch(r.out, /● bash/);
});

test("display.cacheMissMarker says when a request found nothing cached", async (t) => {
  const l = await lab(t, [{ say: "one" }, { say: "two", cached: 0 }]);
  config(l, { display: { cacheMissMarker: true } });
  const r = await l.type([
    [PROMPT, "go\r"],
    ["one", "again\r", 0.8],
    ["two", "\x04", 0.8],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(r.out, /prompt cache missed/);
});

test("Vim's mode shows as omp's signs, and the cursor takes its shape", async (t) => {
  const l = await lab(t, []);
  config(l, { chat: { vim: true }, tui: { vimModeDisplay: "icon" } });
  const r = await l.type([
    [PROMPT, "one two"],
    ["two", ESC, 0.3],
    ["■", "v", 0.3],
    ["◉", ESC, 0.3],
    ["■", "V", 0.3],
    ["≡", ESC, 0.3],
    ["■", "A\x15", 0.3],
    ["", "\x04", 0.8],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.ok(
    r.out.includes(ESC + "[2 q") && r.out.includes(ESC + "[6 q") && r.out.includes(ESC + "[0 q"),
  );
});

test("display.usage.items draws a row under each request", async (t) => {
  const l = await lab(t, [{ calls: [["bash", { command: "true" }]] }, { say: "done" }]);
  config(l, {
    display: {
      usage: {
        items: [
          "request.stamp",
          "request.delta",
          "request.duration",
          "request.input",
          "request.output",
        ],
      },
    },
  });
  const r = await l.type(
    [
      [PROMPT, "go\r"],
      ["done", "\x04", 1.5],
    ],
    "--yolo",
  );
  assert.equal(r.code, 0, r.err + r.out);
  const rows = r.out.match(
    /\d{4}-\d\d-\d\d \d\d:\d\d:\d\d {2}Δ \d+[\d.]*m?s {2}took [\d.]+m?s {2}⤵ \d+ {2}⤴ \d+/g,
  );
  assert.equal(rows?.length, 2, r.out);
});
