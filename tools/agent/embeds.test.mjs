// What an answer gives to be shown: SVG, local pictures, and bars under a table,
// through a real terminal.

import test from "node:test";
import assert from "node:assert/strict";
import { once } from "node:events";
import { mkdirSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";

import { lab } from "./chat-bench.mjs";

const PROMPT = "› ";
const SVG =
  '<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20"/></svg>';
const KITTY = { TERM: "xterm-kitty" };
const DOT =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

async function answered(t, say, env = KITTY, config = {}, ...more) {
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
    ...more,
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

test("a picture at an address is fetched only with tui.remoteEmbeds, by the rules of the web", async (t) => {
  const asked = [];
  const server = createServer((req, res) => {
    asked.push(req.url);
    res.writeHead(200, { "content-type": "image/png" });
    res.end(Buffer.from(DOT, "base64"));
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  const src = `<img src="http://127.0.0.1:${server.address().port}/p.png">`;
  const off = await answered(t, src, KITTY, {}, "--web", "--network", "local");
  assert.equal(drawn(off.out), 0);
  const on = { tui: { remoteEmbeds: true } };
  const shut = await answered(t, src, KITTY, on);
  assert.match(shut.out, /not drawn: the web is closed/);
  const near = await answered(t, src, KITTY, on, "--web");
  assert.match(near.out, /not drawn: .*this computer/);
  asked.length = 0;
  const open = await answered(t, src, KITTY, on, "--web", "--network", "local");
  assert.equal(drawn(open.out), 1, open.out);
  assert.deepEqual(asked, ["/p.png"]);
});

test("autoGraph draws a chart where pictures show, bars elsewhere, off neither", async (t) => {
  const table = "| name | count |\n|---|---|\n| one | 10 |\n| two & more | 20 |";
  const picture = await answered(t, table);
  assert.equal(drawn(picture.out), 1, picture.out);
  assert.doesNotMatch(picture.out, /▇/);
  const plain = { TERM: "xterm", TERM_PROGRAM: "other" };
  const bars = await answered(t, table, plain);
  assert.match(bars.out, /two & more \x1b\[34m▇{34}\x1b\[39m 20/);
  assert.match(bars.out, /one        \x1b\[34m▇{17}\x1b\[39m 10/);
  for (const env of [KITTY, plain]) {
    const off = await answered(t, table, env, { tui: { autoGraph: "off" } });
    assert.doesNotMatch(off.out, /▇/);
    assert.equal(drawn(off.out), 0);
  }
});
