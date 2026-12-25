// `extensionHandlers.toolCallTimeoutMs` and `--no-ui`, through a real chat.

import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { lab } from "./chat-bench.mjs";
import { rpc } from "./rpc-client.mjs";

const SLOW = `export default (pi) => pi.on("tool_call", () => new Promise((done) => setTimeout(done, 2000)));\n`;

async function read(t, config) {
  const l = await lab(t, [{ calls: [["read", { path: "a.txt" }]] }, { say: "done" }]);
  writeFileSync(join(l.src, "a.txt"), "kept\n");
  mkdirSync(join(l.root, "config", "extensions"), { recursive: true });
  writeFileSync(join(l.root, "config", "extensions", "slow.ts"), SLOW);
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(config));
  await l.pipe("go\n");
  return l.asked[1].body.messages.at(-1).content;
}

test("a tool_call handler that is slower than toolCallTimeoutMs blocks the call", async (t) => {
  const said = await read(t, { extensionHandlers: { toolCallTimeoutMs: 500 } });
  assert.match(said, /no answer in 0\.5 seconds/);
  assert.doesNotMatch(said, /kept/);
});

test("within it, or where the value cannot be, the call goes on", async (t) => {
  for (const toolCallTimeoutMs of [5000, -1]) {
    assert.match(await read(t, { extensionHandlers: { toolCallTimeoutMs } }), /kept/);
  }
});

test("--no-ui with --mode rpc runs extensions headless", async (t) => {
  const seen = [];
  for (const more of [[], ["--no-ui"]]) {
    const l = await lab(t, [{ say: "done" }]);
    const out = join(l.root, "ui");
    mkdirSync(join(l.root, "config", "extensions"), { recursive: true });
    writeFileSync(
      join(l.root, "config", "extensions", "ui.ts"),
      `import { writeFileSync } from "node:fs";\nexport default (pi) => pi.on("turn_start", (_e, ctx) => writeFileSync(${JSON.stringify(out)}, String(ctx.hasUI)));\n`,
    );
    const c = rpc(t, l, more);
    await c.wait((f) => f.type === "ready");
    await c.prompt("go");
    assert.equal(await c.close(), 0, c.errors());
    assert.ok(existsSync(out), c.errors());
    seen.push(readFileSync(out, "utf8"));
  }
  assert.deepEqual(seen, ["true", "false"]);
});
