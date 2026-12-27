// The tools that read, change and search files: edit modes, read selectors,
// grep, glob, find and the language server tool.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  statSync,
  symlinkSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { connect } from "node:net";
import { join } from "node:path";
import { test } from "node:test";
import { lab } from "./chat-bench.mjs";
import { answers, config, offered, file, judge, put, run } from "./tools-bench.mjs";

// A language server that finds `bad` wrong and answers anything else.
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
      const text = doc.text ?? m.params.contentChanges[0].text;
      const diagnostics = text.split("\\n").flatMap((l, line) =>
        l.includes("bad") ? [{ range: { start: { line, character: 0 }, end: { line, character: 1 } }, message: "bad thing" }] : []);
      texts[doc.uri] = diagnostics;
      send({ method: "textDocument/publishDiagnostics", params: { uri: doc.uri, diagnostics } });
    } else if (m.method === "initialize") send({ id: m.id, result: { capabilities: { hoverProvider: true } } });
    else if (m.method === "custom/echo") send({ id: m.id, result: m.params });
    else if (m.method === "textDocument/diagnostic") send({ id: m.id, result: { items: texts[doc.uri] ?? [] } });
    else if (m.id !== undefined) send({ id: m.id, result: null });
  }
});
`;

test("edit is sloppy unless set, and keeps what it cannot place", async (t) => {
  const input = (text) => ["edit", { input: text }];
  const { l, said } = await run(
    t,
    [
      input(
        "@@:open a.js\n@@:find\nfunction start() {\n  retries = 1;\n@@:rep\nfunction start() {\n  retries = 3;\n@@:find\nretrunValue\n@@:repn\nreturnValue\n@@:find\nlast();\n@@:after\nmore();",
      ),
      input("@@:open a.js\n@@:find\nsame();\n@@:rep\nother();"),
      input(
        "@@:open a.js\n@@:find\nfunction keep() {\n…\n  end();\n@@:rep\nfunction kept() {\n…\n  end(1);",
      ),
      input("@@:open a.js\n@@:find\nmore();\n@@:rep"),
    ],
    undefined,
    (l) =>
      put(
        l,
        "a.js",
        "function start() {\n  retries = 1;\n  return retrunValue + retrunValueX + retrunValue;\n}\nsame();\nsame();\nfunction keep() {\n  one();\n  two();\n  end();\n}\nlast();\n",
      ),
  );
  const edit = offered(l).find((f) => f.name === "edit");
  assert.match(edit.description, /@@:repn/);
  assert.deepEqual(Object.keys(edit.parameters.properties), ["input"]);
  assert.ok(!offered(l).some((f) => f.name === "apply_patch"));
  assert.match(said[0], /changed a\.js in 4 places/);
  assert.match(said[1], /2 places in a\.js fit/);
  assert.match(said[2], /changed a\.js in 1 place/);
  assert.equal(
    file(l, "a.js"),
    "function start() {\n  retries = 3;\n  return returnValue + retrunValueX + returnValue;\n}\nsame();\nsame();\nfunction kept() {\n  one();\n  two();\n  end(1);\n}\nlast();\n",
  );
});

test("edit.mode picks patch, replace, apply_patch or none, and a model its own", async (t) => {
  const patch = [
    "edit",
    { path: "greet.txt", edits: [{ diff: "@@\n-hello\n+hi" }, { op: "update", rename: "hi.txt" }] },
  ];
  const made = ["edit", { path: "new.txt", edits: [{ op: "create", diff: "a\nb" }] }];
  const a = await run(t, [patch, made], { edit: { mode: "patch" } });
  assert.deepEqual(Object.keys(offered(a.l).find((f) => f.name === "edit").parameters.properties), [
    "path",
    "edits",
  ]);
  assert.equal(file(a.l, "hi.txt"), "hi\n");
  assert.ok(!existsSync(join(a.l.src, "greet.txt")));
  assert.equal(file(a.l, "new.txt"), "a\nb\n");

  const replace = ["edit", { path: "greet.txt", old_string: "hello", new_string: "hey" }];
  const b = await run(t, [replace], { edit: { mode: "replace" } });
  assert.ok(offered(b.l).find((f) => f.name === "edit").parameters.properties.old);
  assert.equal(file(b.l, "greet.txt"), "hey\n");

  const c = await run(t, [["read", { path: "greet.txt" }]], {
    edit: { modelVariants: { m: "apply_patch" } },
  });
  assert.ok(offered(c.l).some((f) => f.name === "apply_patch"));
  assert.ok(!offered(c.l).some((f) => f.name === "edit"));

  const d = await run(t, [replace], { edit: { mode: "none" } });
  assert.ok(!offered(d.l).some((f) => f.name === "edit" || f.name === "apply_patch"));
  assert.match(d.said[0], /editing is off/);
});

test("a near text is found, unless fuzzyMatch is off or it is not near enough", async (t) => {
  const text =
    "\t\tconst total = prices.reduce((sum, price) => sum + price, 0);\n\t\treturn total;\n";
  const near = [
    "edit",
    {
      path: "a.js",
      old: "const total = prices.reduce((sum, price) => sum + price,  0);\nreturn total;",
      new: "return prices.length;",
    },
  ];
  const far = [
    "edit",
    { path: "a.js", old: "const total = prices.map(x);\nreturn total;", new: "x" },
  ];
  const prepare = (l) => put(l, "a.js", text);
  const a = await run(t, [far, near], undefined, prepare);
  assert.match(a.said[0], /not in the file/);
  assert.equal(file(a.l, "a.js"), "\t\treturn prices.length;\n");
  const b = await run(t, [near], { edit: { fuzzyMatch: false } }, prepare);
  assert.match(b.said[0], /not in the file/);
  assert.equal(file(b.l, "a.js"), text);
});

test("generated files are not edited, unless that is allowed", async (t) => {
  const calls = [
    ["edit", { path: "a.go", old: "x = 1", new: "x = 2" }],
    ["write", { path: "a.go", content: "y\n" }],
    ["edit", { path: "Cargo.lock", old: "v", new: "w" }],
  ];
  const go = "// Code generated by protoc-gen-go. DO NOT EDIT.\nx = 1\n";
  const prepare = (l) => {
    put(l, "a.go", go);
    put(l, "Cargo.lock", "v\n");
  };
  const a = await run(t, calls, undefined, prepare);
  for (const said of a.said)
    assert.match(said, /is generated[^]*agent config edit\.blockAutoGenerated false/);
  assert.equal(file(a.l, "a.go"), go);
  const b = await run(t, [calls[0]], { edit: { blockAutoGenerated: false } }, prepare);
  assert.match(b.said[0], /changed a\.go/);
});

test("hashline edits name lines of a tag, and only lines that were shown", async (t) => {
  const tag = (text) =>
    execFileSync("shasum", ["-a", "256"], { input: text }).toString().slice(0, 4).toUpperCase();
  const lines = Array.from({ length: 30 }, (_, i) => `line ${i + 1}`);
  const text = `fn one() {\n  a\n}\n${lines.join("\n")}\n`;
  const head = `[a.rs#${tag(text)}]`;
  const edit = (ops, h = head) => [
    "edit",
    { input: `*** Begin Patch\n${h}\n${ops}\n*** End Patch` },
  ];
  const { l, said } = await run(
    t,
    [
      ["read", { path: "a.rs:1-3" }],
      edit("PUT 20.=20:\n+twenty"),
      edit("PUT 1*:\n+fn two() {\n+  b\n+}\nPUT >5:\n+after two\nCUT 4.=4 @x\nPUT >6 @x"),
      edit("PUT 1.=1:\n+z", "[a.rs#0000]"),
    ],
    { edit: { mode: "hashline" } },
    (l) => put(l, "a.rs", text),
  );
  assert.equal(
    said[0],
    `${head}\n1:fn one() {\n2:  a\n3:}\n4:line 1\n5:line 2\n6:line 3\n[27 more lines, from 7]\n`,
  );
  assert.match(said[1], /line 20 of a\.rs was not shown[^]*20:line 17/);
  assert.match(said[2], /^\[a\.rs#[0-9A-F]{4}\]/);
  assert.match(said[3], /is not what it was/);
  assert.equal(
    file(l, "a.rs"),
    `fn two() {\n  b\n}\nline 2\nafter two\nline 3\nline 1\n${lines.slice(3).join("\n")}\n`,
  );
});

test("read takes selectors, 300 lines unless said, and cuts long lines", async (t) => {
  const lines = Array.from({ length: 1000 }, (_, i) => `l${i + 1}`).join("\n");
  const read = (path) => ["read", { path }];
  const { said } = await run(
    t,
    [
      read("big"),
      read("big:500-501"),
      read("big:-2"),
      read("big:7+1:raw"),
      read("big:1-1,900-900:raw"),
      read("wide"),
      read("t:1"),
    ],
    undefined,
    (l) => {
      put(l, "big", `${lines}\n`);
      put(l, "wide", `${"w".repeat(900)}\n`);
      put(l, "t:1", "a file of that name\n");
    },
  );
  assert.ok(said[0].endsWith("300\tl300\n[700 more lines, from 301]\n"));
  assert.ok(said[1].startsWith("499\tl499\n") && said[1].includes("504\tl504\n[496 more"));
  assert.equal(said[2], "999\tl999\n1000\tl1000\n");
  assert.equal(said[3], "l7\n");
  assert.equal(said[4], "l1\nl900\n");
  assert.equal(said[5], `1\t${"w".repeat(768)}…\n`);
  assert.equal(said[6], "1\ta file of that name\n");
  const plain = await run(t, [read("greet.txt")], {
    read: { lineNumbers: false, defaultLimit: 1 },
    tools: { outputMaxColumns: 0 },
  });
  assert.equal(plain.said[0], "hello\n");
});

test("grep pages by file with context, and glob gives the newest of what fits", async (t) => {
  const { said } = await run(
    t,
    [
      ["code_grep", { pattern: "NEEDLE", i: true }],
      ["grep", { pattern: "nee.le", path: "f01", skip: 0 }],
      ["code_grep", { pattern: "needle", skip: 20 }],
      ["glob", { path: "sub;f01" }],
      ["glob", { pattern: "*.log", gitignore: false }],
    ],
    { grep: { contextBefore: 1, contextAfter: 1 } },
    (l) => {
      for (let i = 1; i <= 23; i++)
        put(l, `f${String(i).padStart(2, "0")}`, "above\nneedle\nbelow\nfar\n");
      mkdirSync(join(l.src, "sub"));
      put(l, "sub/x", "1\n");
      put(l, "a.log", "1\n");
      put(l, ".gitignore", "*.log\n");
    },
  );
  assert.match(said[0], /^f01-1-above\nf01:2:needle\nf01-3-below\n/);
  assert.match(said[0], /\[3 more files; use skip=20/);
  assert.match(said[1], /f01:2:needle/);
  assert.match(said[2], /^f21-1-above/);
  assert.equal(said[3], "f01\n# sub/\nx");
  assert.equal(said[4], "a.log");
});

test("lsp reports after a write, once, and can reload, ask and move", async (t) => {
  const l = await lab(t, [
    { calls: [["write", { path: "a.zz", content: "bad\n" }]] },
    { calls: [["write", { path: "a.zz", content: "ok\nbad\n" }]] },
    { calls: [["lsp", { action: "capabilities", path: "a.zz" }]] },
    {
      calls: [
        ["lsp", { action: "request", path: "a.zz", method: "custom/echo", params: '{"n":7}' }],
      ],
    },
    { calls: [["lsp", { action: "status" }]] },
    { calls: [["lsp", { action: "rename_file", path: "a.zz", to: "d/b.zz" }]] },
    { calls: [["lsp", { action: "reload" }]] },
    { say: "done" },
  ]);
  const server = join(l.src, "server.mjs");
  writeFileSync(server, SERVER, { mode: 0o755 });
  config(l, {
    lsp: { zz: { command: "node", args: [server], fileTypes: [".zz"] } },
  });
  await l.pipe("go\n");
  const said = answers(l);
  assert.match(said[0], /language server says:\na\.zz:1: error: bad thing/);
  assert.doesNotMatch(said[1], /language server says/);
  assert.match(said[2], /hoverProvider/);
  assert.equal(said[3], '{"n":7}');
  assert.match(said[4], /running/);
  assert.match(said[5], /moved a\.zz to d\/b\.zz/);
  assert.equal(file(l, "d/b.zz"), "ok\nbad\n");
  assert.match(said[6], /stopped 1 language server/);
});

test("lsp takes a timeout, checks the whole project and formats or reports an edit", async (t) => {
  const l = await lab(t, [
    { calls: [["edit", { path: "a.zz", old: "ok", new: "bad" }]] },
    { calls: [["lsp", { action: "diagnostics", path: "*", timeout: 60 }]] },
    { say: "done" },
  ]);
  const server = join(l.src, "server.mjs");
  writeFileSync(server, SERVER, { mode: 0o755 });
  put(l, "a.zz", "ok\n");
  config(l, {
    lsp: {
      diagnosticsOnEdit: true,
      requestTimeout: 30,
      zz: { command: "node", args: [server], fileTypes: [".zz"] },
    },
  });
  await l.pipe("go\n");
  const said = answers(l);
  assert.match(said[0], /language server says:\na\.zz:1: error: bad thing/);
  assert.match(said[1], /no checker for this project/);
});

test("find judges passages and reports what reaches the threshold", async (t) => {
  const answer = judge(
    (x) => (x.includes("net.js") ? 0.9 : 0.1),
    (x) => (x.includes("net.js") ? 0.9 : 0.5),
    (x) => (x.includes("net.js") ? 0.9 : 0.05),
  );
  const l = await lab(t, [
    { calls: [["find", { query: "where the retry delay grows", grep_keywords: ["backoff"] }]] },
    // The names, the sketches, then each file's passages.
    answer,
    answer,
    answer,
    answer,
    answer,
    { say: "done" },
  ]);
  config(l, { find: { enabled: "on" } });
  put(l, "net.js", "function backoff(n) {\n  return 2 ** n; // retry delay grows\n}\n");
  put(l, "other.js", "// retry button\n");
  await l.pipe("go\n");
  assert.ok(offered(l).some((f) => f.name === "find"));
  const said = answers(l)[0];
  assert.match(
    said,
    /^1 hit for "where the retry delay grows" \(τ 0\.2\), strongest first\nnet\.js {2}0\.9\n {2}net\.js:1-3 {2}0\.9 {2}return 2 \*\* n;/,
  );
  assert.match(said, /5 requests\]$/);
  const sent = l.asked.slice(1, 6).map((a) => a.body.messages.at(-1).content);
  assert.match(sent[0], /=== 1: net\.js/);
  assert.match(sent[1], /sketch of a passage/);
  assert.ok(sent.slice(2).some((x) => /L2\| {3}return 2 \*\* n;/.test(x)));
  const off = await run(t, [["read", { path: "greet.txt" }]]);
  assert.ok(!offered(off.l).some((f) => f.name === "find"));
});

test("read sums up a long code file and leaves ranges as they are", async (t) => {
  const body = Array.from({ length: 30 }, (_, k) => `    step(${k});`).join("\n");
  const note = Array.from({ length: 8 }, (_, k) => `// line ${k} of the note`).join("\n");
  const code = `${note}\nclass Box {\n  open() {\n${body}\n  }\n  shut() {\n${body}\n  }\n  tiny() {\n    return 1;\n  }\n}\nfunction far() {\n${body}\n}\n`;
  const limits = { read: { summarize: { unfoldUntil: 0 } } };
  const prepare = (l) => {
    put(l, "box.js", code);
    put(l, "box.txt", code);
  };
  const { said } = await run(
    t,
    [
      ["read", { path: "box.js" }],
      ["read", { path: "box.js:12-13" }],
      ["read", { path: "box.txt" }],
    ],
    limits,
    prepare,
  );
  assert.match(
    said[0],
    /class Box \{\n\d+\t {2}open\(\) \{\n…\n\d+\t {2}\}\n\d+\t {2}shut\(\) \{\n…/,
  );
  assert.match(said[0], /return 1;/);
  assert.match(said[0], /function far\(\) \{\n…\n/);
  assert.doesNotMatch(said[0], /line 3 of the note|step\(/);
  assert.match(said[0], /\[…\d+ln elided; re-read needed ranges, e\.g\. box\.js:2-8,/);
  assert.match(said[1], /step\(/);
  assert.match(said[2], /line 3 of the note/);
  const off = await run(
    t,
    [["read", { path: "box.js" }]],
    { read: { summarize: { enabled: false } } },
    prepare,
  );
  assert.match(off.said[0], /step\(29\)/);
});

test("magic mode has a second model write what the first one asks for", async (t) => {
  const write = (edits) => ({ say: JSON.stringify({ edits }) });
  const l = await lab(t, [
    { calls: [["edit", { input: "# a.js\nSet retries to 3.\n# b.js\nRename it.\n" }]] },
    write([{ old_string: "retries = 9", new_string: "retries = 3" }]),
    write([{ old_string: "retries = 1", new_string: "retries = 3" }]),
    write([{ old_string: "nowhere", new_string: "x" }]),
    write([{ old_string: "nowhere", new_string: "x" }]),
    write([{ old_string: "nowhere", new_string: "x" }]),
    { say: "done" },
  ]);
  config(l, { edit: { mode: "magic", magic: { model: "writer" } } });
  put(l, "a.js", "let retries = 1;\nrun();\n");
  put(l, "b.js", "keep();\n");
  await l.pipe("go\n");
  assert.equal(file(l, "a.js"), "let retries = 3;\nrun();\n");
  assert.equal(file(l, "b.js"), "keep();\n");
  assert.equal(l.asked[1].body.model, "writer");
  assert.match(JSON.stringify(l.asked[2].body.messages), /not in the file/);
  const said = answers(l)[0];
  assert.match(said, /\[a\.js\] changed\n@@ line 1\n-let retries = 1;\n\+let retries = 3;/);
  assert.match(said, /\[b\.js\] not applied: `nowhere` is not in the file/);
});

test("find.verifyModel names the judge and find.hitThreshold what counts", async (t) => {
  const l = await lab(t, [
    { calls: [["find", { query: "where the retry delay grows", grep_keywords: ["backoff"] }]] },
    { say: "{}" },
    { say: "{}" },
    { say: '{"1":0.9}' },
    { say: '{"1":0.05}' },
    { say: "done" },
  ]);
  config(l, { find: { verifyModel: "judge-7", hitThreshold: 0.01 } });
  put(l, "net.js", "function backoff(n) {\n  return 2 ** n; // retry delay grows\n}\n");
  put(l, "other.js", "// backoff button\n");
  await l.pipe("go\n");
  // Names and sketches stay with the judge of the chat.
  assert.equal(l.asked[1].body.model, "m");
  assert.equal(l.asked[3].body.model, "judge-7");
  assert.match(answers(l)[0], /^2 hits for .* \(τ 0\.01\)/);
});

test("ask.enabled, lsp.workspaceDiagnostics and edit.blackbox are kept to", async (t) => {
  const a = await run(t, [["lsp", { action: "diagnostics", path: "*" }]], {
    ask: { enabled: false },
    lsp: { workspaceDiagnostics: false },
  });
  assert.ok(!offered(a.l).some((f) => f.name === "ask"));
  assert.match(a.said[0], /lsp\.workspaceDiagnostics/);

  for (const enabled of [true, false]) {
    const b = await run(
      t,
      [["edit", { path: "ok.py", old: "x = 1", new: "x = (" }]],
      { edit: { blackbox: { enabled } } },
      (l) => put(l, "ok.py", "x = 1\n"),
    );
    assert.match(b.said[0], /now has errors/);
    const kept = join(b.l.root, "state", b.l.state()[0], "blackbox.jsonl");
    assert.equal(existsSync(kept), enabled);
  }
});

test("grep takes lines of one file and reads ignored files when told; glob nests folders", async (t) => {
  const { said } = await run(
    t,
    [
      ["grep", { pattern: "needle", path: "f:2-3" }],
      ["grep", { pattern: "needle", path: "x.log" }],
      ["grep", { pattern: "needle", gitignore: false }],
      ["glob", { path: "**/*.c" }],
    ],
    { compaction: { drop_useless: false } },
    (l) => {
      put(l, "f", "needle 1\nneedle 2\nneedle 3\nneedle 4\n");
      put(l, "x.log", "needle ignored\n");
      put(l, ".gitignore", "*.log\n");
      mkdirSync(join(l.src, "a/b/c"), { recursive: true });
      put(l, "a/b/c/one.c", "");
      put(l, "a/b/two.c", "");
    },
  );
  assert.equal(said[0], "f:2:needle 2\nf:3:needle 3\n");
  assert.equal(said[1], "No matches.");
  assert.match(said[2], /x\.log:1:needle ignored/);
  assert.match(said[3], /^# a\/b\/\n(two\.c\n## c\/\none\.c)$/);
});

test("an edit of a line that read only summed up is refused until it is read", async (t) => {
  const body = Array.from({ length: 130 }, (_, k) => `    step(${k});`).join("\n");
  const code = `class Box {\n  open() {\n${body}\n  }\n}\n`;
  const prepare = (l) => put(l, "box.js", code);
  const settings = {
    edit: { mode: "hashline", enforceSeenLines: true },
    read: { summarize: { unfoldUntil: 0 } },
    compaction: { drop_useless: false },
  };
  // The tag is of the file as it is, which the first read gives.
  const tag = createHash("sha256").update(code).digest("hex").slice(0, 4).toUpperCase();
  const swap = ["edit", { input: `[box.js#${tag}]\nPUT 10.=10:\n+    changed();` }];
  const { l, said } = await run(
    t,
    [["read", { path: "box.js" }], swap, ["read", { path: "box.js:9-11" }], swap],
    settings,
    prepare,
  );
  assert.ok(!said[0].includes("step(7);"), said[0]);
  assert.ok(said[0].includes(`#${tag}]`), said[0]);
  assert.match(said[1], /^Failed: line 10 of box\.js was not shown to you/);
  assert.match(readFileSync(join(l.src, "box.js"), "utf8"), /changed\(\);/);
});

test("read.toolResultPreview and read.renderMarkdown show what was read", async (t) => {
  const reads = [
    {
      calls: [
        ["read", { path: "greet.txt" }],
        ["read", { path: "n.md" }],
      ],
    },
    { say: "ok" },
  ];
  const run = async (read) => {
    const l = await lab(t, reads);
    writeFileSync(join(l.src, "n.md"), "# Title\n\nSome **bold** words.\n");
    mkdirSync(join(l.root, "config"), { recursive: true });
    writeFileSync(join(l.root, "config", "config.json"), JSON.stringify({ read }));
    return (await l.pipe("go\n")).out;
  };
  const plain = await run({});
  assert.ok(!plain.includes("hello") && !plain.includes("Title"));
  const previews = await run({ toolResultPreview: true });
  assert.match(previews, /1\thello|  1.*hello/);
  assert.ok(previews.includes("**bold**"));
  const marked = await run({ renderMarkdown: true });
  assert.ok(!marked.includes("hello"));
  assert.ok(marked.includes("Some bold words.") && !marked.includes("**bold**"), marked);
});

test("lsp.shared: the next chat finds the server warm; reload stops it", async (t) => {
  const hover = { calls: [["lsp", { action: "capabilities", path: "a.zz" }]] };
  const l = await lab(t, [
    hover,
    { say: "one" },
    hover,
    { say: "two" },
    { calls: [["lsp", { action: "reload" }]] },
    hover,
    { say: "three" },
  ]);
  const server = join(l.src, "server.mjs");
  const starts = join(l.src, "starts");
  writeFileSync(
    server,
    SERVER.replace(
      "\n",
      `\nimport { appendFileSync } from "node:fs";\nappendFileSync(${JSON.stringify(starts)}, process.pid + "\\n");\n`,
    ),
    { mode: 0o755 },
  );
  put(l, "a.zz", "ok\n");
  config(l, { lsp: { zz: { command: "node", args: [server], fileTypes: [".zz"] } } });
  const started = () => readFileSync(starts, "utf8").trim().split("\n");
  await l.pipe("go\n");
  await l.pipe("again\n");
  assert.equal(started().length, 1);
  assert.match(answers(l).at(-1), /hoverProvider/);
  await l.pipe("restart\n");
  assert.equal(started().length, 2);
  assert.match(answers(l).at(-1), /hoverProvider/);
});

test("lsp.shared: the door opens only to the word, which nothing shows", async (t) => {
  const l = await lab(t, [
    { calls: [["lsp", { action: "capabilities", path: "a.zz" }]] },
    { say: "one" },
    { calls: [["lsp", { action: "capabilities", path: "a.zz" }]] },
    { say: "two" },
    { calls: [["lsp", { action: "capabilities", path: "a.zz" }]] },
    { say: "three" },
  ]);
  const server = join(l.src, "server.mjs");
  const starts = join(l.src, "starts");
  // Slow to answer its greeting, so that the relay can be looked at.
  writeFileSync(
    server,
    SERVER.replace(
      "\n",
      `\nimport { appendFileSync } from "node:fs";\nappendFileSync(${JSON.stringify(starts)}, "x\\n");\n`,
    ).replace(
      'm.method === "initialize") send(',
      'm.method === "initialize") setTimeout(send, 1500, ',
    ),
    { mode: 0o755 },
  );
  put(l, "a.zz", "ok\n");
  config(l, { lsp: { zz: { command: "node", args: [server], fileTypes: [".zz"] } } });
  const started = () => readFileSync(starts, "utf8").trim().split("\n").length;
  const processes = () => execFileSync("ps", ["-eo", "args"], { encoding: "utf8" });
  const folder = join(l.env.AGENT_STATE, "lsp-shared");
  const record = () => join(folder, readdirSync(folder)[0]);

  const first = l.pipe("go\n");
  let shown = "";
  while (!/ relay \d+/.test(shown)) {
    await new Promise((done) => setTimeout(done, 20));
    shown = processes();
  }
  const [port, word, back, holder] = readFileSync(record(), "utf8").split(" ");
  assert.match(word, /^[0-9a-f]{64}$/);
  assert.match(back, /^[0-9a-f]{64}$/);
  assert.notEqual(word, back);
  assert.ok(!shown.includes(word) && !shown.includes(back), shown);
  assert.equal(statSync(record()).mode & 0o777, 0o600);
  assert.equal(statSync(folder).mode & 0o777, 0o700);
  await first;

  // Callers without the word are shut out, and do not make the server busy.
  const call = (says) =>
    new Promise((done) => {
      const at = Date.now();
      const line = connect(Number(port), "127.0.0.1", () => says && line.write(says));
      let heard = "";
      line.on("data", (d) => (heard += d));
      line.on("close", () => done({ heard, after: Date.now() - at }));
      line.on("error", () => {});
    });
  const silent = call("");
  const wrong = await call(`${"0".repeat(64)}\n`);
  assert.equal(wrong.heard, "");
  await l.pipe("again\n");
  assert.equal(started(), 1);
  const quiet = await silent;
  assert.equal(quiet.heard, "");
  assert.ok(quiet.after < 4000, `${quiet.after}`);

  // A record that is a link is not followed.
  const elsewhere = join(l.root, "elsewhere");
  writeFileSync(elsewhere, `${port} ${word} ${back} ${holder}`, { mode: 0o600 });
  const name = record();
  unlinkSync(name);
  symlinkSync(elsewhere, name);
  await l.pipe("third\n");
  assert.equal(started(), 2);
  assert.ok(!lstatSync(name).isSymbolicLink());
  assert.equal(readFileSync(elsewhere, "utf8"), `${port} ${word} ${back} ${holder}`);

  // A holder whose record is gone ends by itself.
  const running = (pid) => {
    try {
      return process.kill(pid, 0);
    } catch {
      return false;
    }
  };
  const last = Number(readFileSync(name, "utf8").split(" ")[3]);
  unlinkSync(name);
  for (let i = 0; i < 100 && (running(last) || running(Number(holder))); i++)
    await new Promise((done) => setTimeout(done, 50));
  assert.ok(!running(last) && !running(Number(holder)));
});

test("lsp.projectConfig off: the project names no language server", async (t) => {
  for (const [projectConfig, said] of [
    [undefined, /hoverProvider/],
    [false, /no language server/i],
  ]) {
    const l = await lab(t, [
      { calls: [["lsp", { action: "capabilities", path: "a.zz" }]] },
      { say: "done" },
    ]);
    writeFileSync(join(l.src, "server.mjs"), SERVER, { mode: 0o755 });
    put(l, "a.zz", "ok\n");
    const zz = { command: "node", args: [join(l.src, "server.mjs")], fileTypes: [".zz"] };
    put(l, "lsp.json", JSON.stringify({ servers: { zz } }));
    config(l, { lsp: { projectConfig } });
    await l.pipe("go\n");
    assert.match(answers(l).at(-1), said);
  }
});

test("lsp keeps the timeout of a call and runs the project's checkers", async (t) => {
  const slow = { action: "request", path: "a.zz", method: "custom/slow", timeout: 5 };
  const l = await lab(t, [
    { calls: [["lsp", slow]] },
    { calls: [["lsp", { action: "diagnostics", path: "*" }]] },
    { say: "done" },
  ]);
  writeFileSync(
    join(l.src, "server.mjs"),
    SERVER.replace(
      "else if (m.id !== undefined)",
      'else if (m.method !== "custom/slow" && m.id !== undefined)',
    ),
    { mode: 0o755 },
  );
  put(l, "a.zz", "ok\n");
  put(l, "tsconfig.json", "{}");
  mkdirSync(join(l.src, "node_modules/.bin"), { recursive: true });
  writeFileSync(
    join(l.src, "node_modules/.bin/tsc"),
    "#!/bin/sh\necho 'a.ts(1,1): error TS1: CHECKED'\n",
    { mode: 0o755 },
  );
  config(l, {
    lsp: { zz: { command: "node", args: [join(l.src, "server.mjs")], fileTypes: [".zz"] } },
  });
  const before = Date.now();
  await l.pipe("go\n");
  const took = Date.now() - before;
  const said = answers(l);
  assert.match(said[0], /did not answer in 5 seconds/);
  assert.ok(took >= 5000 && took < 30000, `${took}`);
  assert.match(said[1], /## tsc --noEmit\na\.ts\(1,1\): error TS1: CHECKED/);
});

test("find gives up at find.timeoutMs and says so", async (t) => {
  const meanwhile = () => new Promise((done) => setTimeout(done, 2500));
  const l = await lab(t, [
    { calls: [["find", { query: "where the retry delay grows", grep_keywords: ["backoff"] }]] },
    { say: '{"1":0.9}', meanwhile },
    { say: "done" },
    { say: "done" },
  ]);
  config(l, { find: { enabled: "on", timeoutMs: 1000 } });
  put(l, "net.js", "function backoff(n) {\n  return 2 ** n;\n}\n");
  await l.pipe("go\n");
  assert.match(answers(l)[0], /stopped by find\.timeoutMs/);
});

test(
  "sandboxed commands do not see the records of shared language servers",
  {
    skip: process.platform !== "linux",
  },
  async (t) => {
    const l = await lab(t, [
      {
        calls: [
          ["bash", { command: "cat state-seen/marker; ls -A state-seen/lsp-shared | wc -l" }],
        ],
      },
      { say: "done" },
    ]);
    // Inside the work folder, which the sandbox shows: /tmp and the like it hides by itself.
    const state = join(l.src, "state-seen");
    mkdirSync(join(state, "lsp-shared"), { mode: 0o700, recursive: true });
    writeFileSync(join(state, "lsp-shared", "record"), "4000 word back 1");
    writeFileSync(join(state, "marker"), "seen\n");
    l.env.AGENT_STATE = state;
    await l.pipe("go\n");
    assert.match(answers(l)[0], /seen\n0/);
  },
);
