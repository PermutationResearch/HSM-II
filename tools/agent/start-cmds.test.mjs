// `shell --timeout`, the flags of `render-system`, and where the providers that
// omp names are.

import test from "node:test";
import assert from "node:assert/strict";
import { execFile, execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdirSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { setTimeout } from "node:timers/promises";

import { lab, BIN } from "./chat-bench.mjs";

const run = (env, args, input = "") =>
  new Promise((done) => {
    const child = execFile(BIN, args, { env }, (e, out, err) =>
      done({ code: e?.code ?? 0, out, err }),
    );
    child.stdin.end(input);
  });

test("shell --timeout stops a command that takes too long, and goes on", async (t) => {
  const l = await lab(t, []);
  const slow = await run(l.env, ["shell", l.src, "--timeout", "500", "--run", "sleep 9; echo no"]);
  assert.notEqual(slow.code, 0);
  assert.doesNotMatch(slow.out, /\bno\b/);
  assert.match(slow.out + slow.err, /timed out after 0\.500 s/, JSON.stringify(slow));
  const quick = await run(l.env, ["shell", l.src, "-t", "5000", "--run", "echo quick"]);
  assert.equal(quick.code, 0, quick.err);
  assert.match(quick.out, /quick/);
  mkdirSync(join(l.src, "inner"));
  // Typed line by line, each once the one before is done.
  const many = spawn(BIN, ["shell", l.src, "--timeout", "1000"], { env: l.env });
  t.after(() => many.stdin.destroy() && many.kill());
  let out = "";
  many.stdout.on("data", (d) => (out += d));
  many.stderr.on("data", (d) => (out += d));
  const see = async (pattern) => {
    for (let k = 0; !pattern.test(out); k++) {
      assert.ok(k < 200, JSON.stringify(out));
      await setTimeout(50);
    }
  };
  // A Mac's bash asks nothing where its input is no terminal.
  many.stdin.write("sleep 9\n");
  await see(/timed out/);
  many.stdin.write("cd inner\n");
  await setTimeout(500);
  many.stdin.write("basename $PWD\n");
  await see(/^inner\r?$/m);
  many.stdin.end("exit\n");
  await once(many, "close");
});

test("render-system takes the model and print mode", async (t) => {
  const l = await lab(t, []);
  const usual = await run(l.env, ["render-system", "--dir", l.src]);
  assert.match(usual.out, /How to speak/, JSON.stringify(usual));
  const args = ["render-system", "--dir", l.src, "-p", "--model", "openai/gpt-shown"];
  const print = await run(l.env, args);
  assert.equal(print.code, 0, print.err);
  assert.doesNotMatch(print.out, /How to speak/);
  assert.match(print.out, /The model you are is openai\/gpt-shown/);
});

test("providers are asked at the addresses their makers give", async (t) => {
  const l = await lab(t, []);
  const hosts = [];
  const proxy = createServer().on("connect", (req, socket) => {
    hosts.push(req.url);
    socket.end("HTTP/1.1 502 no\r\n\r\n");
  });
  proxy.listen(0, "127.0.0.1");
  await once(proxy, "listening");
  t.after(() => proxy.close());
  const env = { ...l.env, HTTPS_PROXY: `http://127.0.0.1:${proxy.address().port}` };
  for (const [name, variable, host] of [
    ["helmcode", "HELMCODE_API_KEY", "api.helmcode.com:443"],
    ["wafer-serverless", "WAFER_SERVERLESS_API_KEY", "pass.wafer.ai:443"],
    ["yolo-auto", "YOLO_AUTO_API_KEY", "yolo-auto.com:443"],
    ["fireworks-nexus", "FIREWORKS_NEXUS_API_KEY", "api.fireworks.ai:443"],
  ]) {
    hosts.length = 0;
    await run({ ...env, [variable]: "not-a-key" }, ["models", name]);
    assert.ok(hosts.includes(host), `${name}: ${hosts}`);
  }
});

test("print mode sends no personality, as render-system -p shows", async (t) => {
  const l = await lab(t, [{ say: "done" }, { say: "done" }]);
  const system = (k) => l.asked[k].body.messages[0].content;
  await l.pipe("", "-p", "hello");
  assert.doesNotMatch(system(0), /How to speak/);
  await l.pipe("hello\n");
  assert.match(system(1), /How to speak/);
});

test("render-system --tool-prompts shows an example call for each tool", async (t) => {
  const l = await lab(t, []);
  const words = ["render-system", "--dir", l.src, "--tool-prompts"];
  const out = execFileSync(BIN, words, { env: l.env, encoding: "utf8" });
  const tools = out.split(/^## /m).slice(1);
  assert.ok(tools.length > 10, out);
  for (const block of tools) {
    const name = block.split("\n")[0];
    const line = block.match(/^Example call \(not sent to the model\): (.*)$/m);
    assert.ok(line, `no example for ${name}`);
    JSON.parse(line[1]);
  }
});
