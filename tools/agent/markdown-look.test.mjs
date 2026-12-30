// How an answer's Markdown is drawn, through a real terminal.

import test from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { lab } from "./chat-bench.mjs";

const PROMPT = "› ";
const ESC = String.fromCharCode(27);

async function answered(t, say, config = {}, env = {}) {
  const l = await lab(t, [{ say }]);
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(config));
  const r = await l.type(
    [
      [PROMPT, "go\r"],
      ["tokens", "\x04", 0.5],
    ],
    env,
  );
  assert.equal(r.code, 0, r.err + r.out);
  return r.out;
}

const CHART =
  "```mermaid\nflowchart TD\n  A[Start] --> B{Choice}\n  B -->|yes| C[Done]\n  B -->|no| D[Stop]\n```";

test("a Mermaid flowchart is drawn in boxes and arrows", async (t) => {
  const out = await answered(t, CHART);
  assert.match(out, /│ Start │/);
  assert.match(out, /│ Choice │/);
  assert.match(out, /▼ yes/);
  assert.match(out, /▼ no/);
  assert.doesNotMatch(out, /flowchart TD/);
});

test("a sequence diagram is drawn as lifelines", async (t) => {
  const out = await answered(
    t,
    "```mermaid\nsequenceDiagram\n  participant A as Client\n  participant B as Server\n  A->>B: hello\n  B-->>A: welcome\n```",
  );
  assert.match(out, /│ Client │/);
  assert.match(out, /hello/);
  assert.match(out, /─+▶/);
  assert.match(out, /◀[─ ]+/);
});

test("renderMermaid off, or a diagram of another kind, shows what was written", async (t) => {
  const off = await answered(t, CHART, { tui: { renderMermaid: false } });
  assert.match(off, /flowchart TD/);
  const pie = await answered(t, '```mermaid\npie\n  "a" : 1\n```');
  assert.match(pie, /"a" : 1/);
});

const MARKED =
  "# Title\n## Under\n\nsome *slanted* and **heavy** words, *.rs stays\n\n```js\nlet a = 1\n```";

test("colorfulMarkdown colours headings by level, and italic", async (t) => {
  const out = await answered(t, MARKED, { tui: { colorfulMarkdown: true } });
  assert.ok(out.includes(`${ESC}[35mTitle`), out);
  assert.ok(out.includes(`${ESC}[36mUnder`), out);
  assert.ok(out.includes(`${ESC}[3m${ESC}[35mslanted`), out);
  assert.ok(out.includes("*.rs"), out);
  const defaults = await answered(t, MARKED);
  assert.ok(defaults.includes(`${ESC}[35mTitle`), defaults);
  assert.ok(defaults.includes(`${ESC}[3m${ESC}[35mslanted`), defaults);
  const plain = await answered(t, MARKED, { tui: { colorfulMarkdown: false } });
  assert.ok(plain.includes("*slanted*"), plain);
  assert.ok(!plain.includes(`${ESC}[35mTitle`), plain);
});

test("codeFrame draws hairlines, false shows the fences, unset shows neither", async (t) => {
  const framed = await answered(t, MARKED, { tui: { codeFrame: true } });
  assert.match(framed, /╌╌ js ╌╌/);
  const fenced = await answered(t, MARKED, { tui: { codeFrame: false } });
  assert.match(fenced, /```js/);
  const bare = await answered(t, MARKED);
  assert.doesNotMatch(bare, /```|╌╌/);
});

test("textSizing doubles a first heading on Kitty only", async (t) => {
  const config = { tui: { textSizing: true } };
  const big = await answered(t, MARKED, config, { TERM: "xterm-kitty" });
  assert.ok(big.includes(`${ESC}]66;s=2;Title${ESC}\\`), big);
  assert.ok(!big.includes("s=2;Under"), big);
  const other = await answered(t, MARKED, config);
  assert.ok(!other.includes("]66;"), other);
});
