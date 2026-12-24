// `agent cleanse` runs a project's checks and has a chat mend what fails.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

test("cleanse fixes the failing check and runs it again", async (t) => {
  const l = await lab(t, [{ calls: [["bash", { command: "touch mended" }]] }, { say: "done" }]);
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(
    join(l.env.AGENT_CONFIG, "config.json"),
    JSON.stringify({ providers: { stand: { url: l.url } } }),
  );
  const script = "test -e mended || { echo 'not mended yet'; exit 1; }";
  writeFileSync(
    join(l.src, "package.json"),
    JSON.stringify({ scripts: { lint: script, test: "exit 0" } }),
  );
  const run = (...words) =>
    new Promise((done) => {
      const child = spawn(BIN, ["cleanse", ...words], { cwd: l.src, env: l.env });
      let out = "";
      for (const x of [child.stdout, child.stderr])
        x.setEncoding("utf8").on("data", (d) => (out += d));
      child.stdin.end();
      child.on("close", (code) => done({ code, out }));
    });
  const r = await run("-a", "-t", "-m", "stand/m");
  assert.equal(r.code, 0, r.out);
  assert.match(r.out, /fails {3}npm run lint/);
  assert.match(r.out, /passes {2}npm run test/);
  assert.match(l.asked[0].body.messages.at(-1).content, /not mended yet/);
  // Nothing left to do: no model is asked.
  const again = await run("-a", "-m", "stand/m");
  assert.equal(again.code, 0, again.out);
  assert.equal(l.asked.length, 2);
});
