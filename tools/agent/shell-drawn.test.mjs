// `display.shellVisualization`, through a real terminal.

import test from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { lab } from "./chat-bench.mjs";

async function ran(t, shellVisualization) {
  const l = await lab(t, [{ calls: [["bash", { command: "echo one\nfalse" }]] }, { say: "ok" }]);
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(
    join(l.root, "config", "config.json"),
    JSON.stringify({ display: { shellVisualization } }),
  );
  const r = await l.type(
    [
      ["› ", "try\r"],
      ["ok", "\x04", 1.2],
    ],
    "--yolo",
  );
  assert.equal(r.code, 0, r.err + r.out);
  return r.out;
}

test("a command is drawn as at a prompt, with how it went", async (t) => {
  const drawn = await ran(t, true);
  assert.match(drawn, /\$\S* echo one\r\n[^\r]*\$\S* false\r\n/);
  assert.match(drawn, /✗ failed[^\r]*line/);
  assert.doesNotMatch(await ran(t, false), /✗ failed/);
});
