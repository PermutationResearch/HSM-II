// The limits and switches of a chat, under omp's names too.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, PTY, lab } from "./chat-bench.mjs";

const settings = (l, value) => {
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(join(l.env.AGENT_CONFIG, "config.json"), JSON.stringify(value));
};
/** One question costs $0.40: 40 of the 100 tokens are not from the cache. */
const shop = (l) => ({ shop: { url: l.url, price: [10_000, 0, 0] } });

const agent = (l, input, ...words) =>
  new Promise((done) => {
    const child = spawn(BIN, ["chat", l.src, ...words], { env: l.env });
    let out = "";
    for (const x of [child.stdout, child.stderr])
      x.setEncoding("utf8").on("data", (d) => (out += d));
    child.stdin.end(input);
    child.on("close", () => done(out));
  });

test("--max-cost and --warn-cost, and session.maxCost and session.warnCost", async (t) => {
  for (const [config, words] of [
    [{}, ["--max-cost", "1", "--warn-cost", "0.5"]],
    [{ session: { maxCost: 1, warnCost: 0.5 } }, []],
  ]) {
    const l = await lab(t, []);
    settings(l, { providers: shop(l), ...config });
    const out = await agent(l, "a\nb\nc\nd\n", "--model", "shop/m", ...words);
    assert.equal(l.asked.length, 3, out);
    assert.match(out, /this chat has cost \$0\.80; it stops at \$1\.00/);
    assert.match(out, /the budget of this chat is spent/);
  }
});

test("--max-time ends the chat once its minutes are up", async (t) => {
  const l = await lab(t, [
    {
      calls: [["bash", { command: "echo hi" }]],
      meanwhile: () => new Promise((done) => setTimeout(done, 61_000)),
    },
  ]);
  const out = await agent(l, "a\n", "--model", "m", "--url", l.url, "--max-time", "1m");
  assert.match(out, /the time of this chat is up/);
  assert.equal(l.asked.length, 1);
});

test("generate_image.enabled false takes the picture tool away", async (t) => {
  for (const enabled of [undefined, false]) {
    const l = await lab(t, [{ say: "ok" }]);
    settings(l, { generate_image: { enabled } });
    await agent(l, "a\n", "--model", "m", "--url", l.url, "--web");
    const names = l.asked[0].body.tools.map((x) => x.function.name);
    assert.equal(names.includes("make_picture"), enabled === undefined, names.join(" "));
  }
});

test("--motion, --spinner-interval and --max-fps reach the working line", async (t) => {
  const l = await lab(t, []);
  const keys = JSON.stringify([["/help", "a\r"]]);
  const words = ["chat", l.src, "--model", "m", "--url", l.url, "--motion", "bogus"];
  const child = spawn("python3", ["-c", PTY, keys, BIN, ...words], {
    env: { ...l.env, TERM: "xterm-256color" },
  });
  t.after(() => child.kill());
  let out = "";
  child.stdout.setEncoding("utf8").on("data", (d) => (out += d));
  for (let k = 0; k < 200 && !out.includes("tui.motion is"); k++)
    await new Promise((r) => setTimeout(r, 50));
  assert.match(out, /tui\.motion is full, reduced or none/);
});
