// omp's `toks`: a text or a file counted offline with downloaded vocabularies.
// The vocabulary here is a small stand-in in tiktoken's form.
import assert from "node:assert/strict";
import { execFile, spawnSync } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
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
  const fetch = (name, input) =>
    new Promise((done) => {
      const child = execFile(
        BIN,
        ["toks", "--fetch", name],
        { env, cwd: root },
        (e, stdout, stderr) => done({ code: e?.code ?? 0, stdout, stderr }),
      );
      child.stdin.end(input);
    });
  // Without a yes nothing is downloaded, and the question names the place.
  let got = await fetch("o200k_base", "n\n");
  assert.match(
    got.stderr,
    /Download o200k_base \(a few MB\) from http:[^]*\[y\/N\][^]*was not fetched/,
  );
  assert.equal((await fetch("qwen3", "")).code, 0);
  assert.deepEqual(asked, []);
  got = await fetch("o200k_base", "y\n");
  assert.match(got.stdout, /fetched o200k_base/);
  got = await fetch("cl100k_base", "yes\n");
  assert.deepEqual(asked, ["/o200k_base.tiktoken", "/cl100k_base.tiktoken"]);
  got = await fetch("llama4", "y\n");
  assert.notEqual(got.code, 0);
  assert.match(got.stderr, /account with its maker[^]*llama4\.json/);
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
  // o200k's pattern keeps a mark with its word: with every start of the word in
  // the vocabulary it merges into one token.
  const marked = Buffer.from(" A\u0302n");
  const kept = join(root, "config", "vocab", "o200k_base.tiktoken");
  const was = readFileSync(kept);
  writeFileSync(
    kept,
    Array.from(
      { length: marked.length - 1 },
      (_, k) => `${marked.subarray(0, k + 2).toString("base64")} ${k}\n`,
    ).join(""),
  );
  const one = JSON.parse((await agent("toks", " A\u0302n", "--json")).stdout);
  assert.equal(one.encodings.find((e) => e.name === "o200k_base").tokens, 1);
  writeFileSync(kept, was);
  // A letter of more than one byte may follow an apostrophe and a letter.
  assert.equal(JSON.parse((await agent("toks", "'sé the", "--json")).stdout).encodings.length, 2);
  // Digits go three at a time, and o200k parts "theThe" where cl100k does not,
  // so only cl100k can merge "eT".
  writeFileSync(join(root, "f.txt"), "12345 theThe\n");
  const file = await agent("toks", join(root, "f.txt"));
  assert.match(file.stdout, /size {3}13B · 13 chars · 1 line\n/);
  assert.match(file.stdout, /o200k_base {8}GPT-4o · o1 · GPT-5\+ +9 +1\.44 +—/);
  assert.match(file.stdout, /cl100k_base {7}GPT-3.5 · GPT-4 +10 +1\.30 +\+11\.1%/);
  assert.match(file.stderr, /claude-v3[^]*not published/);
});

/** A small tokenizer.json of the byte-level kind that Qwen publishes. */
function byteLevel(digits, merges) {
  return JSON.stringify({
    added_tokens: [{ content: "<|end|>" }],
    pre_tokenizer: {
      type: "Sequence",
      pretokenizers: [
        {
          type: "Split",
          pattern: { Regex: `[^\\r\\n\\p{L}\\p{N}]?\\p{L}+|${digits}| ?[^\\s\\p{L}\\p{N}]+|\\s+` },
        },
        { type: "ByteLevel" },
      ],
    },
    model: { type: "BPE", vocab: {}, merges },
  });
}

test("toks counts with a tokenizer.json of the person's", async (t) => {
  const root = mkdtempSync(join(tmpdir(), "agent-toks-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const env = { PATH: process.env.PATH, HOME: root, AGENT_CONFIG: join(root, "config") };
  const count = async (file, text) => {
    const got = await run(BIN, ["toks", "--vocab", file, "--json", text], { env, cwd: root });
    return JSON.parse(got.stdout).encodings[0].tokens;
  };
  const one = join(root, "ones.json");
  // "Ġ" is how a blank is written; merges are pairs or one line each.
  writeFileSync(one, byteLevel("\\p{N}", [["t", "h"], ["th", "e"], ["Ġ", "the"], "1 2"]));
  // " the" is one; "12" stays two, since digits are cut one by one.
  assert.equal(await count(one, " the 12"), 4);
  assert.equal(await count(one, "the<|end|>the"), 3);
  const three = join(root, "threes.json");
  writeFileSync(three, byteLevel("\\p{N}{1,3}", ["1 2"]));
  assert.equal(await count(three, "1212"), 3);
  // Words marked with ▁: a character the vocabulary lacks counts its bytes.
  const spaced = join(root, "spaced.json");
  writeFileSync(
    spaced,
    JSON.stringify({
      normalizer: { type: "Replace", pattern: { String: " " }, content: "▁" },
      model: { type: "BPE", vocab: { "▁": 0, a: 1, b: 2, "▁a": 3 }, merges: ["▁ a", "a b"] },
    }),
  );
  assert.equal(await count(spaced, " ab a é"), 6);
  // Gemma cuts at blanks after writing them as ▁, so nothing is cut: a merge
  // reaches over a line break and a new word.
  const whole = join(root, "whole.json");
  writeFileSync(
    whole,
    JSON.stringify({
      normalizer: { type: "Replace", pattern: { String: " " }, content: "▁" },
      pre_tokenizer: { type: "Split", pattern: { String: " " } },
      model: {
        type: "BPE",
        vocab: { "▁": 0, a: 1, b: 2, "\n": 3 },
        merges: ["a b", "ab \n", "ab\n ▁"],
      },
    }),
  );
  assert.equal(await count(whole, "ab\n a é"), 5);
  // A pair that a merge makes, and that is earlier in the list, goes before the
  // next place of the pair being merged: "abab" ends as "aba" and "b", though
  // "ab ab" would have made it one.
  const order = join(root, "order.json");
  writeFileSync(order, byteLevel("\\p{N}", ["ab a", "a b", "ab ab"]));
  assert.equal(await count(order, "abab"), 2);
  // Where the file's normalizer composes (NFC), so does the count: an "e" with
  // a combining accent is one letter of two bytes, and two Hangul jamo are one
  // syllable of three.
  const composed = join(root, "nfc.json");
  const plain = JSON.parse(byteLevel("\\p{N}", ["1 2"]));
  const accented = `e${String.fromCodePoint(0x301)}`;
  const jamo = String.fromCodePoint(0x1100, 0x1161);
  writeFileSync(composed, JSON.stringify(plain));
  assert.equal(await count(composed, accented), 3);
  writeFileSync(composed, JSON.stringify({ ...plain, normalizer: { type: "NFC" } }));
  assert.equal(await count(composed, accented), 2);
  assert.equal(await count(composed, jamo), 3);
  writeFileSync(one, byteLevel("x", ["1 2"]));
  await assert.rejects(count(one, "a"), /way of cutting a text is not one that is known/);
});
