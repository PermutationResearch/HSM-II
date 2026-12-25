// `speech.enhanced` and `speech.cloud`, with a server that stands in for the
// one that reads aloud.

import test from "node:test";
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { createServer } from "node:http";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { promisify } from "node:util";

import { BIN, lab } from "./chat-bench.mjs";

const PROMPT = "› ";

async function reader(t) {
  const s = { asked: [] };
  const http = createServer(async (req, res) => {
    const body = [];
    for await (const c of req) body.push(c);
    s.asked.push(JSON.parse(Buffer.concat(body).toString()));
    res.end("RIFFsound");
  });
  await new Promise((done) => http.listen(0, "127.0.0.1", done));
  t.after(() => {
    http.closeAllConnections();
    http.close();
  });
  s.url = `http://127.0.0.1:${http.address().port}/v1`;
  return s;
}

function settings(l, value) {
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(value));
}

test("speech.cloud reads with the model of the role speech", async (t) => {
  const far = await reader(t);
  const l = await lab(t, []);
  l.env.FAR_KEY = "sk-voice";
  settings(l, {
    providers: { far: { url: far.url, key_env: "FAR_KEY" } },
    modelRoles: { speech: "far/talks" },
    voice: { speaker: "far/reader", play_file: "true" },
    speech: { cloud: true },
  });
  await promisify(execFile)(BIN, ["say", "hi"], { cwd: l.src, env: l.env });
  assert.equal(far.asked[0].model, "talks");
});

test("speech.enhanced has the answer rewritten before it is read", async (t) => {
  const l = await lab(t, [{ say: "Run `ls -l`." }, { say: "List the files." }]);
  const heard = join(l.root, "heard");
  settings(l, {
    voice: { aloud: true, say: `cp "$TEXT_FILE" ${heard}; : > "$OUT"`, play_file: "true" },
    speech: { enhanced: true },
  });
  const r = await l.type([
    [PROMPT, "go\r"],
    ["tokens", "\x04", 4],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(l.asked[1].body.messages.at(-1).content, /natural spoken prose[^]*ls -l/);
  assert.ok(existsSync(heard), r.out);
  assert.equal(readFileSync(heard, "utf8").trim(), "List the files.");
});
