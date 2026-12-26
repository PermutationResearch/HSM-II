// `agent spot` ranks a file's lines against a stand-in Spotlight server.
// The stand-in lives in this process, so the agent is started without blocking
// the event loop.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { once } from "node:events";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

async function serve(t, scores) {
  const asked = [];
  const server = createServer(async (req, res) => {
    const body = JSON.parse((await req.setEncoding("utf8").toArray()).join(""));
    asked.push({ url: req.url, auth: req.headers.authorization, body });
    res.setHeader("content-type", "application/json");
    res.end(JSON.stringify({ answers: { line: { scores } }, usage: { input_tokens: 12 } }));
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  return { asked, url: `http://127.0.0.1:${server.address().port}/v1/spotlight` };
}

async function run(cwd, env, args, input) {
  const child = spawn(BIN, args, { cwd, env, stdio: ["pipe", "pipe", "pipe"] });
  let out = "";
  let err = "";
  child.stdout.setEncoding("utf8").on("data", (x) => (out += x));
  child.stderr.setEncoding("utf8").on("data", (x) => (err += x));
  child.stdin.end(input ?? "");
  const [code] = await once(child, "close");
  return { code, out, err };
}

test("spot prints heat digits from Spotlight, and --json keeps the scores", async (t) => {
  const l = await lab(t, []);
  writeFileSync(join(l.src, "notes.txt"), "keep me\nskip me\n");
  const stand = await serve(t, [0.9, 0.1]);
  const env = {
    ...l.env,
    STENCIL_API_KEY: "st-1",
    AGENT_OVERLAY: JSON.stringify({ spotlight: { url: stand.url } }),
  };
  const plain = await run(l.src, env, ["spot", "notes.txt"]);
  assert.equal(plain.code, 0, plain.err);
  assert.match(plain.out, /1 8 │ keep me/);
  assert.match(plain.out, /2 1 │ skip me/);
  assert.equal(stand.asked[0].url, "/v1/spotlight");
  assert.equal(stand.asked[0].auth, "Bearer st-1");
  assert.deepEqual(stand.asked[0].body.items, ["keep me", "skip me"]);
  assert.equal(stand.asked[0].body.questions.line.probe.includes("understanding"), true);

  const json = await run(l.src, env, ["spot", "notes.txt", "--query", "what to keep", "--json"]);
  assert.equal(json.code, 0, json.err);
  const got = JSON.parse(json.out);
  assert.deepEqual(got.scores, [0.9, 0.1]);
  assert.equal(got.heat, "81");
  assert.equal(stand.asked[1].body.state.task, "what to keep");

  const piped = await run(l.src, env, ["spotlight", "-", "--name", "bash.md"], "alpha\nbeta\n");
  assert.equal(piped.code, 0, piped.err);
  assert.match(piped.out, /alpha/);
});

test("spot refuses to run without a key, and when settings turn Spotlight off", async (t) => {
  const l = await lab(t, []);
  writeFileSync(join(l.src, "notes.txt"), "keep me\n");
  const none = await run(l.src, { ...l.env, STENCIL_API_KEY: "" }, ["spot", "notes.txt"]);
  assert.notEqual(none.code, 0);
  assert.match(none.err, /stencil/i);

  const off = await run(
    l.src,
    {
      ...l.env,
      STENCIL_API_KEY: "st-1",
      AGENT_OVERLAY: JSON.stringify({ models: { noSpotlight: true } }),
    },
    ["spot", "notes.txt"],
  );
  assert.notEqual(off.code, 0);
  assert.match(off.err, /disabled/);
});
