// `display.shellVisualization`, through a real terminal.

import test from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { lab } from "./chat-bench.mjs";

const usual = "echo one\nfalse";

async function ran(t, shellVisualization, command = usual, more = {}, typed = []) {
  const l = await lab(t, [{ calls: [["bash", { command }]] }, { say: "ok" }]);
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(
    join(l.root, "config", "config.json"),
    JSON.stringify({ display: { shellVisualization }, ...more }),
  );
  const r = await l.type([["› ", "try\r"], ...typed, ["ok", "\x04", 1.2]], "--yolo");
  assert.equal(r.code, 0, r.err + r.out);
  const told = l.asked[1].body.messages.find((m) => m.role === "tool").content;
  return { out: r.out, told };
}

test("a command is drawn as at a prompt, with how it went", async (t) => {
  const drawn = (await ran(t, true)).out;
  assert.match(drawn, /\$\S* echo one\r\n[^\r]*\$\S* false\r\n/);
  assert.match(drawn, /✗ failed[^\r]*line/);
  assert.doesNotMatch((await ran(t, false)).out, /✗ failed/);
});

const plain = (s) => s.replace(/\x1b\[[0-9;]*m/g, "");

test("each command is shown with how it ended, and what the model reads is unchanged", async (t) => {
  const command = [
    "f() { false; echo in-f; return 3; }",
    "f",
    'echo "$?"',
    "set -x",
    "echo last >/dev/null",
    "set +x",
    "true | false",
    "echo $_",
    "set -eu",
    "g() { :; }; g",
  ].join("\n");
  const off = await ran(t, false, command);
  const on = await ran(t, true, command, {}, [["ok", "/replay\r", 1]]);
  assert.equal(on.told, off.told);
  const steps = plain(on.out);
  assert.match(
    steps,
    /✗ 3 f \d+ms\r\n {4}✗ 1 false \d+ms\r\n {4}✓ echo in-f \d+ms\r\n {4}✗ 3 return 3/,
  );
  assert.match(steps, /✓ echo "\$\?" \d+ms/);
  assert.equal(steps.match(/✓ set -x \d+ms/g)?.length, 2, steps);
  assert.doesNotMatch(steps, /__trace|__shell_end|trap |eval "\$1"/);
  assert.doesNotMatch(on.told, /unexpected EOF/);
});

test("a shell that cannot tell its commands is named once", async (t) => {
  const r = await ran(t, true, "echo one", { shellPath: { shellPath: "/bin/sh" } });
  assert.match(r.out, /that takes bash 5 or later/);
});
