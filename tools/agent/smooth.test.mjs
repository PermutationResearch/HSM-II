// `display.smoothStreaming`, through a real terminal.

import test from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { BIN, lab, PTY } from "./chat-bench.mjs";

const WORDS = Array.from({ length: 200 }, (_, i) => `w${i}${i % 10 === 9 ? "\n" : " "}`).join("");

// How many separate writes of the screen brought words of the answer.
async function writes(t, smoothStreaming) {
  const l = await lab(t, [{ say: "", later: [WORDS], wait: 500 }]);
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(
    join(l.root, "config", "config.json"),
    JSON.stringify({ display: { smoothStreaming } }),
  );
  const keys = [
    ["› ", "go\r"],
    ["tokens", "\x04", 0.8],
  ];
  // The same driver, passing on each read as it comes.
  const live = PTY.replace("seen+=d", "seen+=d;os.write(1,d)").replace(
    "sys.stdout.buffer.write(seen);",
    "",
  );
  const args = [
    "-c",
    live,
    JSON.stringify(keys),
    BIN,
    "chat",
    l.src,
    "--url",
    l.url,
    "--model",
    "m",
  ];
  const child = spawn("python3", args, { env: { ...l.env, TERM: "xterm-256color" } });
  let chunks = 0;
  let out = "";
  child.stdout.setEncoding("utf8").on("data", (x) => {
    out += x;
    if (/\bw\d+ w\d+/.test(x)) chunks += 1;
  });
  const code = await new Promise((done) => child.on("close", done));
  assert.equal(code, 0, out);
  assert.match(out, /w199/);
  return chunks;
}

test("a large piece is written in steps with smoothStreaming, at once without", async (t) => {
  const at_once = await writes(t, false);
  const stepped = await writes(t, true);
  assert.ok(at_once <= 2 && stepped >= 6, `${at_once} and ${stepped}`);
});

test("an answer in many pieces is not held up by each of them", async (t) => {
  // 400 lines at once: 12 ms or more for each would be five seconds and up.
  const code = Array.from(
    { length: 400 },
    (_, i) => `    let value_${i} = compute(alpha, ${i}) + ${i * 7}`,
  );
  const l = await lab(t, [{ say: "", later: [...code.map((c) => `${c}\n`), "the end"], wait: 0 }]);
  const began = Date.now();
  const r = await l.type([
    ["› ", "go\r"],
    ["the end", "\x04", 0.1],
  ]);
  assert.equal(r.code, 0, r.err);
  assert.match(r.out, /value_399/);
  assert.ok(Date.now() - began < 4_000, `${Date.now() - began} ms`);
});
