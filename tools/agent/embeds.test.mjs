// What an answer gives to be shown: SVG, local pictures, and bars under a table,
// through a real terminal.

import test from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { lab } from "./chat-bench.mjs";

const PROMPT = "› ";
const SVG =
  '<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20"/></svg>';
const KITTY = { TERM: "xterm-kitty" };

async function answered(t, say, env = KITTY, config = {}) {
  const l = await lab(t, [{ say }]);
  writeFileSync(join(l.src, "p.svg"), SVG);
  writeFileSync(
    join(l.src, "p.gif"),
    Buffer.from("R0lGODlhAQABAAAAACwAAAAAAQABAAACAkQBADs=", "base64"),
  );
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(config));
  const r = await l.type(
    [
      [PROMPT, "go\r"],
      ["tokens", "\x04", 1],
    ],
    env,
  );
  assert.equal(r.code, 0, r.err + r.out);
  return { out: r.out, told: l.asked[0].body.messages.at(-1).content };
}

const drawn = (out) => (out.match(/\x1b_Ga=T/g) ?? []).length;
const block = (svg) => "Here:\n\n```svg\n" + svg + "\n```";

test("an SVG block is drawn, and the model is told it may", async (t) => {
  const r = await answered(t, block(SVG));
  assert.equal(drawn(r.out), 1, r.out);
  assert.match(r.told, /as SVG/);
});

test("an SVG that reaches for a file or another address is not drawn", async (t) => {
  for (const href of ["file:///etc/passwd", "http://192.0.2.1/x.png", "/etc/hostname"]) {
    const r = await answered(
      t,
      block(`<svg xmlns="http://www.w3.org/2000/svg"><image href="${href}"/></svg>`),
    );
    assert.equal(drawn(r.out), 0, href);
  }
});

test("renderSvg off, or a plain terminal, draws nothing and says nothing of it", async (t) => {
  const off = await answered(t, block(SVG), KITTY, { tui: { renderSvg: false } });
  assert.equal(drawn(off.out), 0);
  assert.doesNotMatch(off.told, /as SVG/);
  const plain = await answered(t, block(SVG), { TERM: "xterm", TERM_PROGRAM: "other" });
  assert.equal(drawn(plain.out), 0);
  assert.doesNotMatch(plain.told, /terminal shows pictures/);
});

test("a picture of the checkout is drawn, one outside it or far away is not", async (t) => {
  const r = await answered(t, '<img src="p.gif">');
  assert.equal(drawn(r.out), 1, r.out);
  for (const src of ["/etc/x.png", "../p.gif", "https://192.0.2.1/p.png"]) {
    const other = await answered(t, `<img src="${src}">`);
    assert.equal(drawn(other.out), 0, src);
  }
});

test("autoGraph draws bars under a table of numbers, off draws none", async (t) => {
  const table = "| name | count |\n|---|---|\n| one | 10 |\n| two | 20 |";
  const r = await answered(t, table);
  assert.match(r.out, /two \x1b\[34m▇{40}\x1b\[39m 20/);
  assert.match(r.out, /one \x1b\[34m▇{20}\x1b\[39m 10/);
  const off = await answered(t, table, KITTY, { tui: { autoGraph: "off" } });
  assert.doesNotMatch(off.out, /▇/);
});
