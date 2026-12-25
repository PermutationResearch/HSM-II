// The account of where a chat stands, after it has waited, through a real
// terminal.

import test from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { lab } from "./chat-bench.mjs";

const PROMPT = "› ";

async function waited(t, config, expected) {
  const l = await lab(t, [{ say: "one" }, { say: "the tests pass; next, the docs" }]);
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(config));
  const r = await l.type([[PROMPT, "go\r"], expected]);
  assert.equal(r.code, 0, r.err + r.out);
  return { asked: l.asked, out: r.out, state: l.env.AGENT_STATE };
}

test("after recap.idleSeconds a chat says where it stands, once", async (t) => {
  const r = await waited(t, { recap: { enabled: true, idleSeconds: 1 } }, [
    "recap: the tests pass",
    "\x04",
    2,
  ]);
  assert.equal(r.asked.length, 2);
  assert.match(r.asked[1].body.messages.at(-1).content, /where this work stands/);
  // Kept for `archive.recaps()`.
  const [chat] = readdirSync(r.state).filter((n) => n.startsWith("chat-"));
  assert.match(readFileSync(join(r.state, chat, "recaps.txt"), "utf8"), /the tests pass/);
});

test("without it nothing more is asked", async (t) => {
  const r = await waited(t, { recap: { idleSeconds: 1 } }, ["tokens", "\x04", 2.5]);
  assert.equal(r.asked.length, 1);
});
