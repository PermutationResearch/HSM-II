// A picture a tool answers with is drawn where the terminal can, through a real
// terminal.

import test from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { crc32, deflateSync } from "node:zlib";

import { lab } from "./chat-bench.mjs";

const PROMPT = "› ";
const ESC = String.fromCharCode(27);
// A black PNG of 200 by 100.
const chunk = (type, data) => {
  const body = Buffer.concat([Buffer.from(type), data]);
  const out = Buffer.alloc(body.length + 8);
  out.writeUInt32BE(data.length, 0);
  body.copy(out, 4);
  out.writeUInt32BE(crc32(body), body.length + 4);
  return out;
};
const PNG = Buffer.concat([
  Buffer.from("89504e470d0a1a0a", "hex"),
  chunk("IHDR", Buffer.from("000000c8000000640800000000", "hex")),
  chunk("IDAT", deflateSync(Buffer.alloc(201 * 100))),
  chunk("IEND", Buffer.alloc(0)),
]);

async function read(t, env, config = {}, times = 1) {
  const calls = Array.from({ length: times }, () => ["read", { path: "p.png" }]);
  const l = await lab(t, [{ calls }, { say: "seen" }]);
  writeFileSync(join(l.src, "p.png"), PNG);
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
  assert.match(r.out, /\[a picture\]/);
  assert.ok(!r.out.slice(0, r.out.indexOf("]")).includes("iVBOR"));
  return r.out;
}

test("kitty is sent the PNG, fitted to its proportions", async (t) => {
  const out = await read(t, { TERM: "xterm-kitty" });
  // A Mac's `sips` writes a colour profile too: then it goes in more than one piece.
  assert.match(out, /_Ga=T,f=100,q=2,i=1,c=20,r=5,m=[01];iVBOR/);
});

test("iTerm2 is sent it within maxInlineImageColumns and Rows", async (t) => {
  const out = await read(
    t,
    { TERM_PROGRAM: "iTerm.app" },
    { tui: { maxInlineImageColumns: 30, maxInlineImageRows: 6 } },
  );
  assert.ok(out.includes("]1337;File=inline=1;width=30;height=6;preserveAspectRatio=1:"), out);
});

test("maxInlineImages takes the oldest away", async (t) => {
  const out = await read(t, { TERM: "xterm-kitty" }, { tui: { maxInlineImages: 1 } }, 2);
  assert.ok(out.includes(`${ESC}_Ga=d,d=I,q=2,i=1${ESC}\\`), out);
});

test("showImages off, or a terminal without graphics, says only that there is one", async (t) => {
  const off = await read(t, { TERM: "xterm-kitty" }, { terminal: { showImages: false } });
  assert.ok(!off.includes(`${ESC}_G`), off);
  const plain = await read(t, { TERM: "xterm", TERM_PROGRAM: "other" });
  assert.ok(!plain.includes(`${ESC}_G`) && !plain.includes("]1337"), plain);
});
