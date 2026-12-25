// Tool settings of omp that another test reads only at their usual value.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { lab } from "./chat-bench.mjs";

const config = (l, value) => {
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(value));
};
const answers = (l) =>
  l.asked
    .at(-1)
    .body.messages.filter((m) => m.role === "tool")
    .map((m) => m.content);
const put = (l, path, text, mode) => {
  mkdirSync(join(l.src, path, ".."), { recursive: true });
  writeFileSync(join(l.src, path), text, { mode });
};

async function run(t, calls, settings = {}, prepare = () => {}) {
  const l = await lab(t, [...calls.map((c) => ({ calls: [c] })), { say: "done" }]);
  config(l, settings);
  prepare(l);
  const began = Date.now();
  const r = await l.pipe("go\n");
  return { l, said: answers(l), ms: Date.now() - began, r };
}

test("read.summarize limits say what is left out", async (t) => {
  const steps = (n) => Array.from({ length: n }, (_, k) => `    step(${k});`).join("\n");
  const note = Array.from({ length: 8 }, (_, k) => `// line ${k} of the note`).join("\n");
  const code = `${note}\nfunction short() {\n${steps(8)}\n}\nfunction long() {\n${steps(30)}\n}\n`;
  const read = async (summarize) =>
    (
      await run(
        t,
        [["read", { path: "box.js" }]],
        { read: { summarize: { minTotalLines: 1, ...summarize } } },
        (l) => put(l, "box.js", code),
      )
    ).said[0];
  const usual = await read({ unfoldUntil: 0 });
  assert.equal((usual.match(/step\(/g) ?? []).length, 0);
  assert.doesNotMatch(usual, /line 3 of the note/);
  // Bodies and comments under their minimum are kept whole.
  const body = await read({ unfoldUntil: 0, minBodyLines: 20 });
  assert.equal((body.match(/step\(/g) ?? []).length, 8);
  const comment = await read({ unfoldUntil: 0, minCommentLines: 20 });
  assert.match(comment, /line 3 of the note/);
  // Unfolding stops before the file would be shown beyond the limit.
  const open = await read({ unfoldUntil: 100, unfoldLimit: 100 });
  const held = await read({ unfoldUntil: 100, unfoldLimit: 20 });
  assert.ok((held.match(/step\(/g) ?? []).length < (open.match(/step\(/g) ?? []).length, held);
});

test("wait.idleTimeout is how long wait blocks", async (t) => {
  const { said, ms } = await run(
    t,
    [
      ["bash", { command: "sleep 60", background: true }],
      ["wait", {}],
    ],
    // The job is not to be waited for once the chat is over.
    { wait: { idleTimeout: "9s" }, async: { printWake: false } },
  );
  assert.ok(ms >= 9000 && ms < 45000, `${ms} ${said[1]}`);
});

test("completion.notify and error.notify ring after a long turn, or not", async (t) => {
  const slow = { calls: [["bash", { command: "sleep 11" }]] };
  const rang = async (settings, end) => {
    const l = await lab(t, [slow, end]);
    // Where the terminal reads a program status, that is all it is sent.
    config(l, { ...settings, terminal: { programStatus: false } });
    const r = await l.type([
      ["› ", "go\r"],
      [end.status ? "400" : "finished", "\u0004"],
    ]);
    const got = r.out.includes("\u001b]99;i=agent");
    return got;
  };
  const done = { say: "finished" };
  const failed = { status: 400, body: "no" };
  assert.deepEqual(
    await Promise.all([
      rang({}, done),
      rang({ completion: { notify: "off" } }, done),
      rang({ error: { notify: "on" } }, failed),
      rang({}, failed),
    ]),
    [true, false, true, false],
  );
});

// Answers diagnostics for a line with `bad` in it, formats to upper case and
// never answers a hover.
const SERVER = `#!/usr/bin/env node
let got = Buffer.alloc(0);
const send = (m) => {
  const body = JSON.stringify({ jsonrpc: "2.0", ...m });
  process.stdout.write("Content-Length: " + Buffer.byteLength(body) + "\\r\\n\\r\\n" + body);
};
const texts = {};
process.stdin.on("data", (d) => {
  got = Buffer.concat([got, d]);
  for (;;) {
    const at = got.indexOf("\\r\\n\\r\\n");
    const n = Number(/Content-Length: (\\d+)/.exec(got.subarray(0, at))?.[1]);
    if (at < 0 || got.length < at + 4 + n) return;
    const m = JSON.parse(got.subarray(at + 4, at + 4 + n));
    got = got.subarray(at + 4 + n);
    const doc = m.params?.textDocument;
    if (m.method === "textDocument/didOpen" || m.method === "textDocument/didChange") {
      texts[doc.uri] = doc.text ?? m.params.contentChanges[0].text;
      const diagnostics = texts[doc.uri].split("\\n").flatMap((l, line) =>
        l.includes("bad") ? [{ range: { start: { line, character: 0 }, end: { line, character: 1 } }, message: "bad thing" }] : []);
      send({ method: "textDocument/publishDiagnostics", params: { uri: doc.uri, diagnostics } });
    } else if (m.method === "textDocument/formatting") {
      const lines = (texts[doc.uri] ?? "").split("\\n");
      send({ id: m.id, result: [{ range: { start: { line: 0, character: 0 }, end: { line: 0, character: lines[0].length } }, newText: lines[0].toUpperCase() }] });
    } else if (m.method === "initialize") send({ id: m.id, result: { capabilities: { hoverProvider: true, documentFormattingProvider: true } } });
    else if (m.method !== "textDocument/hover" && m.id !== undefined) send({ id: m.id, result: null });
  }
});
`;

const zz = (l, more = {}) => {
  put(l, "server.mjs", SERVER, 0o755);
  return {
    lsp: {
      zz: { command: "node", args: [join(l.src, "server.mjs")], fileTypes: [".zz"] },
      ...more,
    },
  };
};

test("lsp.formatOnWrite formats what was written", async (t) => {
  for (const [formatOnWrite, text] of [
    [true, "HELLO\n"],
    [false, "hello\n"],
  ]) {
    const l = await lab(t, [
      { calls: [["write", { path: "a.zz", content: "hello\n" }]] },
      { say: "done" },
    ]);
    config(l, zz(l, { formatOnWrite }));
    await l.pipe("go\n");
    assert.equal(readFileSync(join(l.src, "a.zz"), "utf8"), text);
  }
});

test("lsp.requestTimeout ends a request that is not answered", async (t) => {
  const l = await lab(t, [
    { calls: [["lsp", { action: "hover", path: "a.zz", line: 1, symbol: "x" }]] },
    { say: "done" },
  ]);
  config(l, zz(l, { requestTimeout: 25 }));
  put(l, "a.zz", "x\n");
  const began = Date.now();
  await l.pipe("go\n");
  const ms = Date.now() - began;
  assert.ok(ms >= 25000 && ms < 60000, `${ms} ${answers(l)[0]}`);
  assert.match(answers(l)[0], /^Failed: /);
});

test("lsp.localBinaries takes a server the project brings", async (t) => {
  for (const [localBinaries, found] of [
    [true, true],
    [false, false],
  ]) {
    const l = await lab(t, [
      { calls: [["write", { path: "a.ts", content: "bad\n" }]] },
      { say: "done" },
    ]);
    config(l, { lsp: { localBinaries, diagnosticsOnWrite: true } });
    put(l, "node_modules/.bin/typescript-language-server", SERVER, 0o755);
    await l.pipe("go\n");
    assert.equal(/bad thing/.test(JSON.stringify(l.asked.at(-1).body)), found);
  }
});

test("eval.autoProvision false makes no package folder", async (t) => {
  const { said } = await run(t, [["eval", { language: "javascript", code: "%bun add left-pad" }]], {
    eval: { autoProvision: false },
  });
  assert.match(said[0], /eval\.autoProvision is off/);
});

test("edit hashline: MV moves a file and REM deletes it", async (t) => {
  const tag = createHash("sha256").update("hello\n").digest("hex").slice(0, 4).toUpperCase();
  const section = (path, op) => ["edit", { input: `[${path}#${tag}]\n${op}` }];
  const { l } = await run(
    t,
    [
      ["read", { path: "greet.txt" }],
      section("greet.txt", "MV docs/hi.txt"),
      ["read", { path: "docs/hi.txt" }],
      ["write", { path: "gone.txt", content: "hello\n" }],
      section("gone.txt", "REM"),
    ],
    { edit: { mode: "hashline" } },
  );
  assert.ok(!existsSync(join(l.src, "greet.txt")) && !existsSync(join(l.src, "gone.txt")));
  assert.equal(readFileSync(join(l.src, "docs/hi.txt"), "utf8"), "hello\n");
});

test("omp's names for arguments are taken too", async (t) => {
  const { said } = await run(t, [
    ["code_grep", { pattern: "HELLO", case: false }],
    ["code_grep", { pattern: "HELLO", case: true }],
    ["lsp", { action: "rename", file: "a.zz", symbol: "x", new_name: "y", apply: false }],
  ]);
  assert.match(said[0], /greet\.txt/);
  assert.doesNotMatch(said[1], /greet\.txt/);
  assert.match(said[2], /nothing was changed/);
});

test("lsp takes `file`, and a closed folder is closed under that name too", async (t) => {
  const l = await lab(t, [
    { calls: [["lsp", { action: "diagnostics", file: "secret/a.zz" }]] },
    { say: "done" },
  ]);
  put(l, "secret/a.zz", "bad\n");
  config(l, { ...zz(l), tools: { restrictedFolders: ["secret"] } });
  await l.pipe("go\n");
  assert.doesNotMatch(answers(l)[0], /bad thing/);
  assert.match(answers(l)[0], /needs the person's leave/);
});
