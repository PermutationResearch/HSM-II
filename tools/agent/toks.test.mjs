// omp's `toks`: a text or a file counted offline with downloaded vocabularies.
// The vocabulary here is a small stand-in in tiktoken's form.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { promisify } from "node:util";
import { BIN } from "./chat-bench.mjs";

const run = promisify(execFile);

/** Every byte, then a few merges, each with its rank. */
function vocabulary() {
  const all = Array.from({ length: 256 }, (_, b) => Buffer.from([b]));
  for (const t of ["eT", "th", "he", "the", " the"]) all.push(Buffer.from(t));
  return all.map((t, rank) => `${t.toString("base64")} ${rank}`).join("\n") + "\n";
}

test("toks counts a text and a file with the vocabularies it was told to fetch", async (t) => {
  const root = mkdtempSync(join(tmpdir(), "agent-toks-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const asked = [];
  const server = createServer((req, res) => {
    asked.push(req.url);
    res.end(vocabulary());
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  const env = {
    PATH: process.env.PATH,
    HOME: root,
    AGENT_CONFIG: join(root, "config"),
    AGENT_STATE: join(root, "state"),
    AGENT_VOCAB_URL: `http://127.0.0.1:${server.address().port}`,
  };
  const agent = (...words) => run(BIN, words, { env, cwd: root });
  await assert.rejects(agent("toks", "the then"), /toks --fetch all/);
  const got = await agent("toks", "--fetch", "all");
  assert.match(got.stdout, /fetched o200k_base/);
  assert.deepEqual(asked, ["/o200k_base.tiktoken", "/cl100k_base.tiktoken"]);
  // "the" is one token, " then" is " the" and "n".
  const told = JSON.parse((await agent("toks", "the then", "--json")).stdout);
  assert.deepEqual(
    told.encodings.map((e) => [e.name, e.tokens]),
    [
      ["o200k_base", 3],
      ["cl100k_base", 3],
    ],
  );
  assert.deepEqual([told.source.kind, told.bytes, told.chars, told.lines], ["text", 8, 8, 1]);
  // Digits go three at a time, and o200k parts "theThe" where cl100k does not,
  // so only cl100k can merge "eT".
  writeFileSync(join(root, "f.txt"), "12345 theThe\n");
  const file = await agent("toks", join(root, "f.txt"));
  assert.match(file.stdout, /size {3}13B · 13 chars · 1 line\n/);
  assert.match(file.stdout, /o200k_base {8}GPT-4o · o1 · GPT-5\+ +9 +1\.44 +—/);
  assert.match(file.stdout, /cl100k_base {7}GPT-3.5 · GPT-4 +10 +1\.30 +\+11\.1%/);
  assert.match(file.stderr, /claude-v3[^]*not published/);
});
