// The account of where a chat stands, after it has waited, through a real
// terminal.

import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, mkdirSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { lab } from "./chat-bench.mjs";

const PROMPT = "› ";

const chatOf = (r) => readdirSync(r.state).find((n) => n.startsWith("chat-"));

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
  assert.ok(!existsSync(join(r.state, chatOf(r), "recaps.txt")), "kept without archive.enabled");
});

test("with archive.enabled a recap is kept for its owner alone", async (t) => {
  const settings = { recap: { enabled: true, idleSeconds: 1 }, archive: { enabled: true } };
  const r = await waited(t, settings, ["recap: the tests pass", "\x04", 2]);
  const file = join(r.state, chatOf(r), "recaps.txt");
  assert.match(readFileSync(file, "utf8"), /the tests pass/);
  assert.equal(statSync(file).mode & 0o777, 0o600);
});

test("without it nothing more is asked", async (t) => {
  const r = await waited(t, { recap: { idleSeconds: 1 } }, ["tokens", "\x04", 2.5]);
  assert.equal(r.asked.length, 1);
});
