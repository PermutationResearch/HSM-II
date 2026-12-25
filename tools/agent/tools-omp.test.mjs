// The tools as omp has them: edit modes, read selectors, bash rules, what is
// left out of long output, switches, grep, glob and the language server tool.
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
import { BIN, lab } from "./chat-bench.mjs";

const answers = (l) =>
  l.asked
    .at(-1)
    .body.messages.filter((m) => m.role === "tool")
    .map((m) => m.content);
const config = (l, value) => {
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(value));
};
const offered = (l) => l.asked[0].body.tools.map((t) => t.function);
const file = (l, name) => readFileSync(join(l.src, name), "utf8");
const put = (l, name, text) => writeFileSync(join(l.src, name), text);

/** Makes the calls one after the other and gives their answers. */
async function run(t, calls, settings, prepare) {
  const l = await lab(t, [...calls.map((c) => ({ calls: [c] })), { say: "done" }]);
  if (settings) config(l, settings);
  prepare?.(l);
  await l.pipe("go\n");
  return { l, said: answers(l) };
}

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

test("bash.patterns deny in every mode, and allow only what they can see", async (t) => {
  const bash = (command) => ["bash", { command }];
  const settings = {
    tools: { approvalMode: "always-ask" },
    bash: {
      patterns: [
        { match: "rm -rf *", approval: "deny" },
        { match: "echo *", approval: "allow" },
        { match: "*", approval: "prompt" },
      ],
    },
  };
  const { said } = await run(
    t,
    [bash("echo fine"), bash("echo a; rm -rf b"), bash("ls"), bash("echo a && echo b")],
    settings,
  );
  assert.equal(said[0], "fine\n");
  assert.match(said[1], /bash\.patterns does not allow/);
  assert.match(said[2], /needs the person's leave/);
  assert.match(said[3], /needs the person's leave/);
  const chain = await run(t, [bash("echo a && echo b")], {
    tools: settings.tools,
    bash: { allowCompoundCommands: true, patterns: settings.bash.patterns },
  });
  assert.equal(chain.said[0], "a\nb\n");
});

test("the interceptor points to the tool, and gitGuard keeps the checkout", async (t) => {
  const bash = (command) => ["bash", { command }];
  const calls = [
    bash("cat greet.txt"),
    bash("cd . && grep h greet.txt"),
    bash("echo hello > made"),
    bash("echo hello | grep h"),
    bash("echo hi 2>&1"),
    bash("git stash"),
    bash("git stash list"),
    bash("git switch -c other"),
  ];
  const { l, said } = await run(t, calls, {
    bashInterceptor: { enabled: true },
    bash: { gitGuard: true },
  });
  assert.match(said[0], /Use the `read` tool/);
  assert.match(said[1], /Use the `code_grep` tool/);
  assert.match(said[2], /Use the `write` tool/);
  assert.equal(said[3], "hello\n");
  assert.equal(said[4], "hi\n");
  assert.match(said[5], /bash\.gitGuard/);
  assert.doesNotMatch(said[6], /gitGuard/);
  assert.match(said[7], /bash\.gitGuard/);
  assert.ok(!existsSync(join(l.src, "made")));
  const off = await run(t, [bash("cat greet.txt")]);
  assert.equal(off.said[0], "hello\n");
});

test("tools.approval, restrictedFolders and toolInterceptor rules hold", async (t) => {
  const calls = [
    ["read", { path: "secret/a" }],
    ["glob", { pattern: "secret/*" }],
    ["bash", { command: "cat secret/a" }],
    ["write", { path: "b", content: "x" }],
    ["bash", { command: "curl example.com" }],
    ["code_grep", { pattern: "x" }],
  ];
  const { said } = await run(
    t,
    calls,
    {
      tools: { restrictedFolders: ["secret"], approval: { write: "prompt", grep: "deny" } },
      toolInterceptor: {
        enabled: true,
        rules: [
          { tools: ["bash"], pattern: "curl", message: "No network here.", suggestedTool: "read" },
        ],
      },
    },
    (l) => {
      mkdirSync(join(l.src, "secret"));
      put(l, "secret/a", "s\n");
    },
  );
  assert.match(said[0], /needs the person's leave/);
  assert.match(said[1], /needs the person's leave/);
  assert.match(said[2], /needs the person's leave/);
  assert.match(said[3], /needs the person's leave/);
  assert.match(said[4], /No network here\. \(use `read`\)/);
  assert.match(said[5], /tools\.approval does not allow grep/);
});

test("long output keeps its head and tail, and noise of known programs is left out", async (t) => {
  const bash = (command, more) => ["bash", { command, ...more }];
  const long = `i=0; while [ $i -lt 3000 ]; do echo "row $i ....................................."; i=$((i+1)); done`;
  const cargo = "./cargo build";
  const noisy = `#!/bin/sh\nfor i in $(seq 40); do echo "   Compiling crate$i v1.0"; done; echo "error: broke"\n`;
  const prepare = (l) => writeFileSync(join(l.src, "cargo"), noisy, { mode: 0o755 });
  const { said } = await run(
    t,
    [bash(long), bash(cargo), bash("sleep 5", { timeout: 1 })],
    {
      tools: { artifactHeadBytes: 1, artifactTailBytes: 1 },
    },
    prepare,
  );
  assert.ok(said[0].startsWith("row 0 ") && said[0].length < 2500, `${said[0].length}`);
  assert.match(said[0], /bytes left out[^]*row 2999[^]*all of it is in \S+output-/);
  assert.doesNotMatch(said[1], /Compiling/);
  assert.match(said[1], /error: broke\n\[40 lines of progress[^]*\[raw output: \S+raw-/);
  assert.match(said[2], /stopped after 1 seconds/);
  const off = await run(
    t,
    [bash(cargo), bash("sleep 3", { timeout: 60 })],
    {
      shellMinimizer: { enabled: false },
      tools: { maxTimeout: 1 },
    },
    prepare,
  );
  assert.match(off.said[0], /Compiling crate40/);
  assert.match(off.said[1], /stopped after 1 seconds/);
});

test("switched off tools are neither offered nor run", async (t) => {
  const off = {
    bash: { enabled: false },
    glob: { enabled: false },
    grep: { enabled: false },
    lsp: { enabled: false },
    eval: { js: false },
  };
  const { l, said } = await run(
    t,
    [
      ["bash", { command: "echo x" }],
      ["eval", { language: "javascript", code: "1" }],
    ],
    off,
  );
  const names = offered(l).map((f) => f.name);
  for (const name of ["bash", "job", "glob", "code_grep", "lsp"])
    assert.ok(!names.includes(name), name);
  assert.ok(names.includes("eval") && names.includes("read"));
  assert.match(said[0], /switched off/);
  assert.match(said[1], /javascript cells are switched off/);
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
    else if (m.method === "textDocument/rename" || m.method === "workspace/willRenameFiles") {
      const user = m.method === "workspace/willRenameFiles" && m.params.files[0].oldUri.replace(/[^/]*$/, "user.zz");
      const uri = user || doc.uri;
      const range = { start: { line: 0, character: 0 }, end: { line: 0, character: 3 } };
      const there = !user || process.getBuiltinModule("fs").existsSync(new URL(user));
      send({ id: m.id, result: there ? { changes: { [uri]: [{ range, newText: "new" }] } } : null });
    } else if (m.method === "custom/echo") send({ id: m.id, result: m.params });
    else if (m.method === "textDocument/diagnostic") send({ id: m.id, result: { items: texts[doc.uri] ?? [] } });
    else if (m.id !== undefined) send({ id: m.id, result: null });
  }
});
`;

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

test("fuzzy threshold, own patterns, env names and direnv hold", async (t) => {
  const bash = (command) => ["bash", { command }];
  const typo = [
    "edit",
    { path: "a.js", old: "const totl = prices.reduce((sum, price) => sum + price, 0);", new: "x;" },
  ];
  const prepare = (l) =>
    put(l, "a.js", "const total = prices.reduce((sum, price) => sum + price, 0);\n");
  const near = await run(t, [typo], undefined, prepare);
  assert.equal(file(near.l, "a.js"), "x;\n");
  const exact = await run(t, [typo], { edit: { fuzzyThreshold: 1 } }, prepare);
  assert.match(exact.said[0], /not in the file/);

  const env = await run(t, [bash("FOO=1 echo ok"), bash("BAR=1 echo ok")], {
    tools: { approvalMode: "always-ask" },
    bash: {
      allowedEnvVars: ["FOO"],
      patterns: [
        { match: "echo *", approval: "allow" },
        { match: "*", approval: "prompt" },
      ],
    },
  });
  assert.equal(env.said[0], "ok\n");
  assert.match(env.said[1], /needs the person's leave/);

  const own = await run(t, [bash("ls"), bash("cat greet.txt")], {
    bashInterceptor: {
      enabled: true,
      patterns: [{ pattern: "^ls", tool: "glob", message: "Use glob." }],
    },
  });
  assert.match(own.said[0], /Use glob\./);
  assert.equal(own.said[1], "hello\n");
});

test("spill threshold, tail lines and the saved size are settings", async (t) => {
  const bash = ["bash", { command: "seq 1 400" }];
  const a = await run(t, [bash], {
    tools: { artifactSpillThreshold: 1, artifactHeadBytes: 0, artifactTailLines: 3 },
  });
  assert.match(a.said[0], /398\n399\n400\n/);
  assert.doesNotMatch(a.said[0], /\n397\n/);
  const b = await run(
    t,
    [
      ["bash", { command: "seq 1 2000000" }],
      ["bash", { command: 'wc -c < "$(ls -S "$TMPDIR"/output-*.txt | head -1)"' }],
    ],
    { tools: { artifactMaxBytes: 1 }, shellMinimizer: { enabled: false } },
  );
  assert.ok(Number(b.said[1]) > 0 && Number(b.said[1]) < 1_200_000, b.said[1]);
});

test("the minimizer takes only, except and a most", async (t) => {
  const noisy = `#!/bin/sh\nfor i in $(seq 40); do echo "   Compiling crate$i v1.0"; done; echo "error: broke"\n`;
  const prepare = (l) => writeFileSync(join(l.src, "cargo"), noisy, { mode: 0o755 });
  for (const shellMinimizer of [
    { only: ["git"] },
    { except: ["cargo"] },
    { maxCaptureBytes: 10 },
  ]) {
    const a = await run(t, [["bash", { command: "./cargo build" }]], { shellMinimizer }, prepare);
    assert.match(a.said[0], /Compiling crate40/, JSON.stringify(shellMinimizer));
  }
});

test("each tool switch refuses its tool", async (t) => {
  const calls = [
    ["github", { op: "repo_view" }],
    ["gitlab", { op: "repo_view" }],
    ["debug", { action: "status" }],
    ["context", { action: "mark" }],
    ["ast_grep", { pat: "x" }],
    ["bash", { command: "sleep 1", background: true }],
    ["eval", { language: "py", code: "1" }],
  ];
  const off = {
    github: { enabled: false },
    gitlab: { enabled: false },
    debug: { enabled: false },
    checkpoint: { enabled: false },
    astGrep: { enabled: false },
    astEdit: { enabled: false },
    launch: { enabled: false },
    eval: { py: false },
  };
  const { l, said } = await run(t, calls, off);
  const names = offered(l).map((f) => f.name);
  for (const name of ["github", "gitlab", "debug", "context", "ast_grep", "ast_edit"])
    assert.ok(!names.includes(name), name);
  for (const [i, one] of said.entries())
    assert.match(one, /switched off|launch\.enabled/, calls[i][0]);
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

// The requests of a stage come at once, so the judge answers by what it is asked.
const judge = (names, sketches, passages) => (body) => {
  const asked = body.messages.at(-1).content;
  if (!asked.startsWith("For each numbered")) return { say: "done" };
  const items = asked.split("\n=== ").slice(1);
  const by = asked.startsWith("For each numbered file name")
    ? names
    : asked.startsWith("For each numbered sketch")
      ? sketches
      : passages;
  return { say: JSON.stringify(Object.fromEntries(items.map((x, k) => [k + 1, by(x)]))) };
};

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

test("a question rings the terminal and may go unanswered after ask.timeout", async (t) => {
  const ask = { calls: [["ask", { question: "Which one?" }]] };
  const l = await lab(t, [ask, { say: "done" }]);
  config(l, { ask: { timeout: 1 } });
  const r = await l.type([
    ["› ", "go\r"],
    ["14 out", "\u0004"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(answers(l)[0], /gave no answer/);
  assert.ok(r.out.includes("\u001b]9;"), "it rings");

  const q = await lab(t, [ask, { say: "done" }]);
  config(q, { ask: { timeout: 1, notify: "off" } });
  const quiet = await q.type([
    ["› ", "go\r"],
    ["14 out", "\u0004"],
  ]);
  assert.ok(!quiet.out.includes("\u001b]9;"), "it does not ring");
});

test("jobs have a most, python a program and a kernel way, ssh one connection", async (t) => {
  const job = (name) => ["bash", { command: "sleep 30", background: true, name }];
  const a = await run(t, [job("one"), job("two")], { async: { maxJobs: 1 } });
  assert.match(a.said[0], /started as one/);
  assert.match(a.said[1], /async\.maxJobs/);

  const cell = (code) => ["eval", { language: "python", code }];
  const b = await run(
    t,
    [cell("x = 1\nimport os\nprint(os.environ.get('WHO'))"), cell("print(x)")],
    { python: { interpreter: "./mine", kernelMode: "per-call" } },
    (l) =>
      writeFileSync(join(l.src, "mine"), '#!/bin/sh\nWHO=mine exec python3 "$@"\n', {
        mode: 0o755,
      }),
  );
  assert.equal(b.said[0], "mine");
  assert.match(b.said[1], /NameError/);

  for (const multiplexing of [true, false]) {
    const c = await run(
      t,
      [["ssh", { host: "box", command: "true" }]],
      { ssh: { hosts: ["box"], multiplexing } },
      (l) => {
        writeFileSync(join(l.root, "ssh"), '#!/bin/sh\necho "$@"\n', { mode: 0o755 });
        l.env.SSH_BIN = join(l.root, "ssh");
      },
    );
    // A socket's path must be short, so a long settings folder has no sharing.
    const short = join(c.l.root, "config/cm").length <= 60;
    assert.equal(/ControlMaster=auto/.test(c.said[0]), multiplexing && short, c.said[0]);
  }
});

test("git.enabled false leaves the branch out of the status line", async (t) => {
  for (const enabled of [true, false]) {
    const l = await lab(t, [{ say: "ok" }]);
    config(l, { git: { enabled } });
    const r = await l.type([
      ["› ", "hi\r"],
      ["7 out", "\u0004"],
    ]);
    assert.equal(r.code, 0, r.err + r.out);
    assert.equal(r.out.includes("· main"), enabled, r.out);
  }
});

test("todo takes one operation at a time and keeps one task in progress", async (t) => {
  const { said } = await run(t, [
    [
      "todo",
      {
        op: "init",
        list: [
          { phase: "A", items: ["one", "two"] },
          { phase: "B", items: ["three"] },
        ],
      },
    ],
    ["todo", { op: "done", task: "one" }],
    ["todo", { op: "done", task: "nine" }],
    ["todo", { op: "append", phase: "B", items: ["four"] }],
    ["todo", { op: "drop", phase: "B" }],
    ["todo", { op: "rm" }],
    ["todo", { op: "init", items: [{ text: "an object", state: "open" }] }],
  ]);
  assert.match(said[0], /Remaining items \(3\):\n {2}- one \[in_progress\] \(A\)/);
  assert.match(said[1], /two \[in_progress\][^]*Phase A: 1 of 2 closed[^]*\[x\] one/);
  assert.match(said[2], /Errors: there is no task nine/);
  assert.match(said[3], /three \[pending\] \(B\)[^]*four \[pending\]/);
  assert.match(said[4], /\[-\] three\n {2}\[-\] four/);
  assert.equal(said[5], "Todo list cleared.");
  assert.match(said[6], /each of `items` is the text of a task/);
});

test("context_notes replaces its notebook, and manage_skill and learn take omp's words", async (t) => {
  const body = "Run it twice.";
  const { l, said } = await run(
    t,
    [
      ["context_notes", {}],
      ["context_notes", { text: "port 80" }],
      ["context_notes", { text: "port 81" }],
      ["context_notes", {}],
      ["manage_skill", { action: "update", name: "twice", description: "d", body }],
      ["manage_skill", { action: "create", name: " Twice ", description: "d", body }],
      ["manage_skill", { action: "create", name: "twice", description: "d", body }],
      [
        "learn",
        {
          memory: "The port is 81.",
          skill: { action: "update", name: "twice", description: "again", body },
        },
      ],
    ],
    { autolearn: { enabled: true } },
  );
  assert.ok(offered(l).some((f) => f.name === "learn"));
  assert.match(said[0], /No context notes/);
  assert.equal(said[3], "port 81");
  assert.match(said[4], /there is no skill twice/);
  assert.match(said[5], /saved/);
  assert.match(said[6], /use update/);
  assert.match(said[7], /kept|known|saved/);
  assert.match(
    readFileSync(join(l.root, "config", "skills", "twice", "SKILL.md"), "utf8"),
    /again/,
  );
});

test("wait blocks until a job ends, and says when there is nothing to wait for", async (t) => {
  const { said } = await run(t, [
    ["wait", {}],
    ["bash", { command: "sleep 2; echo ripe", background: true, name: "fruit" }],
    ["wait", {}],
    ["wait", {}],
  ]);
  assert.equal(said[0], "Nothing to wait for");
  assert.match(said[2], /ripe[^]*ended with 0/);
  assert.equal(said[3], "Nothing to wait for");
});

test("checkpoint and rewind are offered when set, and rewind is asked for", async (t) => {
  const l = await lab(t, [
    { calls: [["checkpoint", { goal: "find the port" }]] },
    { say: "forgot" },
    { calls: [["rewind", { report: "it is 81" }]] },
    { say: "done" },
  ]);
  config(l, { checkpoint: { enabled: true } });
  await l.pipe("go\n");
  const sent = JSON.stringify(l.asked.map((a) => a.body.messages));
  assert.match(sent, /Checkpoint: find the port/);
  assert.match(sent, /You MUST call rewind/);
  assert.match(JSON.stringify(l.asked.at(-1).body.messages), /went back[^"]*it is 81/);
});

const FORM = `<form>
<p>Before we deploy.</p>
<fieldset><legend>Database</legend>
<label><input type="radio" name="db" value="pg" checked> Postgres</label>
<label><input type="radio" name="db" value="lite"> SQLite</label>
</fieldset>
<p>What else?</p>
<input type="checkbox" name="extra" value="ci" id="ci"><label for="ci">CI</label>
<input type="checkbox" name="extra" value="docs"> <label>Docs</label>
<label>Replicas <input type="number" name="replicas" value="1" max="10"></label>
<label>Name <input name="title" value="api" pattern="[a-z]+"></label>
<input type="hidden" name="v" value="2">
</form>`;

const DOWN = "\u001b[B";

test("ask shows the whole form on one screen and checks it when sent", async (t) => {
  const l = await lab(t, [{ calls: [["ask", { html: FORM }]] }, { say: "done" }]);
  const r = await l.type([
    ["› ", "go\r"],
    // SQLite, with a note; CI and an answer of one's own; too many replicas.
    [
      "[ Send ]",
      `${DOWN} nsmall\r${DOWN}${DOWN} ${DOWN}${DOWN}terraform${DOWN}\u007f99${DOWN}${DOWN}\r`,
    ],
    ["at most 10", `\u007f\u007f7${DOWN}${DOWN}\r`],
    ["14 out", "\u0004"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(r.out, /Other: /);
  assert.match(r.out, /Before we deploy\./);
  const said = answers(l)[0];
  assert.match(said, /^User answers:\n/);
  assert.deepEqual(JSON.parse(said.slice(said.indexOf("{"), said.indexOf("\nOption notes"))), {
    db: "lite",
    extra: ["ci", "terraform"],
    replicas: 7,
    title: "api",
    v: "2",
  });
  assert.match(said, /Option notes:\n- db \/ SQLite: small$/);
});

test("a booldeck is answered card by card, and stands alone in its form", async (t) => {
  const html = `<form><booldeck yes="Keep" no="Drop"><card name="logs"><p>Keep the logs?</p></card>
<card name="dumps"><p>Keep the dumps?</p></card><card name="cores"><p>Keep the cores?</p></card></booldeck></form>`;
  const mixed = `<form><input name="x"><booldeck><card name="a">A?</card></booldeck></form>`;
  const l = await lab(t, [
    { calls: [["ask", { html }]] },
    { calls: [["ask", { html: mixed }]] },
    { say: "done" },
  ]);
  const r = await l.type([
    ["› ", "go\r"],
    // Yes; a note and no; back to the first to change it, and skip the last.
    ["Card 1 of 3", "\u001b[C"],
    ["Card 2 of 3", "\u001b[Alater\r\u001b[D"],
    ["Card 3 of 3", "\r"],
    ["not every card is decided", `${DOWN}${DOWN}ns\r`],
    ["21 out", "\u0004"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  const [said, refused] = answers(l);
  assert.equal(
    said,
    'User answers:\n{\n  "logs": false,\n  "dumps": false\n}\nOption notes:\n- dumps / Drop: later',
  );
  assert.match(refused, /a <booldeck> form holds only cards; `x`/);
});

test("pictures pasted into a form's answers go to the model", async (t) => {
  const dot =
    "iVBORw0KGgoAAAANSUhEUgAAAAIAAAADCAIAAAA2iEnWAAAAFElEQVR4nGP4z8AARAwMDP///wcAGvAE/CdX1kkAAAAASUVORK5CYII=";
  const html = `<form><label>Why <textarea name="why"></textarea></label></form>`;
  const l = await lab(t, [{ calls: [["ask", { html }]] }, { say: "done" }]);
  config(l, { images: { noAutoResize: true } });
  const png = join(l.root, "shot.png");
  writeFileSync(png, Buffer.from(dot, "base64"));
  const clip = join(l.root, "clip.sh");
  writeFileSync(clip, `#!/bin/sh\ncp '${png}' "$1"\necho ok\n`, { mode: 0o755 });
  const r = await l.type(
    [
      ["› ", "go\r"],
      // One dragged in as a path, one from the clipboard, one taken out again.
      ["[ Send ]", `see \u001b[200~${png}\u001b[201~\u001b[200~${png}\u001b[201~\u007f and \u0016`],
      ["[Image #3]", `${DOWN}\r`],
      ["14 out", "\u0004"],
    ],
    { PICTURE_PASTE_BIN: clip },
  );
  assert.equal(r.code, 0, r.err + r.out);
  const messages = l.asked[1].body.messages;
  const tool = messages.findLast((m) => m.role === "tool").content;
  assert.match(tool, /^\[the 2 pictures follow\]\nUser answers:/);
  assert.match(tool, /"why": "see \[Image #1, 2x3\] and \[Image #2, 2x3\]"/);
  const shown = messages.filter((m) => m.content?.[0]?.type === "image_url");
  assert.equal(shown.length, 2);
  assert.equal(shown[0].content[0].image_url.url, `data:image/png;base64,${dot}`);
});

test("a form nobody fills in submits what it holds after ask.timeout", async (t) => {
  const l = await lab(t, [{ calls: [["ask", { html: FORM }]] }, { say: "done" }]);
  config(l, { ask: { timeout: 1 } });
  const r = await l.type([
    ["› ", "go\r"],
    ["14 out", "\u0004"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  const said = answers(l)[0];
  assert.match(said, /^No answer before the timeout/);
  assert.deepEqual(JSON.parse(said.slice(said.indexOf("{"))), {
    db: "pg",
    replicas: 1,
    title: "api",
    v: "2",
  });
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

test("bash.direnv loads .envrc, within its time, unless off", async (t) => {
  for (const [bash, script, said] of [
    [{}, "echo 'export WHO=mine'", "got mine"],
    [{ direnv: "off" }, "echo 'export WHO=mine'", "got"],
    [{ direnvLoadTimeoutMs: 1000 }, "sleep 20; echo 'export WHO=mine'", "got"],
  ]) {
    const a = await run(t, [["bash", { command: 'echo "got $WHO"' }]], { bash }, (l) => {
      put(l, ".envrc", "");
      mkdirSync(join(l.src, "bin"));
      writeFileSync(join(l.src, "bin", "direnv"), `#!/bin/sh\n${script}\n`, { mode: 0o755 });
      l.env.PATH = `${join(l.src, "bin")}:${l.env.PATH}`;
    });
    assert.equal(a.said[0].trim(), said, JSON.stringify(bash));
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

test("eval takes omp's fields, calls other tools from a cell, and loads and installs", async (t) => {
  const py = (code, more) => ["eval", { language: "py", code, ...more }];
  const js = (code) => ["eval", { language: "js", code }];
  const { l, said } = await run(
    t,
    [
      py("x = 41", { title: "set" }),
      py("print((await tool.read({'path': 'greet.txt'})).strip()[-5:]); x + 1", { timeout: 0 }),
      js("const r = await tool.glob({ path: '*.py' }); r"),
      py("write('made.txt', 'by cell\\n'); read('made.txt')"),
      py("%load lib.py"),
      py("twice(x)", { reset: false }),
      py("await tool.eval({})"),
      py("%pip install --no-index nothing-at-all"),
      js("%bun add left-pad"),
      js("%environment project"),
      js("%bun add is-odd"),
      py("import os; os.environ.get('ST_AGENT'), os.environ.get('ST_API_KEY')", { reset: true }),
      py("1", { timeout: 9999 }),
    ],
    { eval: { envPassthrough: { prefixes: ["ST_"] } }, compaction: { drop_useless: false } },
    (l) => {
      put(l, "lib.py", "def twice(n):\n    return n * 2\n");
      const bin = join(l.root, "bin");
      mkdirSync(bin);
      writeFileSync(join(bin, "bun"), '#!/bin/sh\necho "bun $* in $(basename "$PWD")"\n', {
        mode: 0o755,
      });
      l.env.PATH = `${bin}:${l.env.PATH}`;
      l.env.ST_AGENT = "seen";
      l.env.ST_API_KEY = "never";
    },
  );
  const offered_ = offered(l).find((f) => f.name === "eval").parameters;
  assert.deepEqual(offered_.properties.language.enum, ["py", "js"]);
  assert.equal(said[0], "[no output]");
  assert.equal(said[1], "hello\n42");
  assert.match(said[2], /lib\.py/);
  assert.equal(said[3], "'by cell\\n'");
  assert.equal(said[5], "82");
  assert.match(said[6], /eval is called directly/);
  assert.match(said[7], /pip ended with/);
  assert.match(
    said[8],
    /bun add --ignore-scripts left-pad in js-packages\ninstalled into this chat's/,
  );
  assert.equal(said[9], "packages now go to the project");
  assert.match(said[10], /bun add --ignore-scripts is-odd in src\ninstalled into the project/);
  assert.equal(said[11], "('seen', None)");
  assert.match(said[12], /^\[timeout 9999 s → 3600 s\]\n/);
});

test("a form takes notes on options, and draws its pictures where the terminal can", async (t) => {
  const html = `<form><p>Which one?</p><img src="shot.png" alt="the graph"><svg aria-label="a map"><text>inside</text></svg>
<label><input type="radio" name="db" value="pg"> Postgres</label><label><input type="radio" name="db" value="lite"> SQLite</label></form>`;
  const png =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
  const l = await lab(t, [{ calls: [["ask", { html }]] }, { say: "done" }]);
  put(l, "shot.png", Buffer.from(png, "base64"));
  l.env.TERM_PROGRAM = "iTerm.app";
  const r = await l.type([
    ["› ", "go\r"],
    // A note on SQLite without choosing it; Postgres chosen, with a note.
    ["[ Send ]", `${DOWN}ntoo small\r\u001b[A nit is what we run\r${DOWN}${DOWN}${DOWN}\r`],
    ["done", "\u0004"],
  ]);
  assert.equal(r.code, 0, r.err + r.out);
  assert.match(r.out, /\[picture: the graph\]/);
  assert.match(r.out, /\[picture: a map\]/);
  assert.ok(!r.out.includes("inside"));
  assert.ok(r.out.includes(`\u001b]1337;File=inline=1;height=12:${png}\u0007`));
  assert.equal(
    answers(l)[0],
    'User answers:\n{\n  "db": "pg"\n}\nOption notes:\n- db / Postgres: it is what we run\n- db / SQLite (not chosen): too small',
  );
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

test("async.printWake is on: a piped run waits for a job and wakes the model", async (t) => {
  const steps = [
    { calls: [["bash", { command: "sleep 1; echo built", background: true }]] },
    { say: "started" },
    { say: "it is built" },
  ];
  const off = await lab(t, steps);
  config(off, { async: { printWake: false } });
  await off.pipe("go\n");
  assert.equal(off.asked.length, 2);
  const on = await lab(t, steps);
  await on.pipe("go\n");
  assert.equal(on.asked.length, 3);
  assert.match(on.asked[2].body.messages.at(-1).content, /\[the job \S+ ended with 0\]/);

  // A service is not waited for.
  const served = await lab(t, [
    { calls: [["bash", { command: "sleep 40", background: true, name: "server" }]] },
    { say: "started" },
  ]);
  const from = Date.now();
  await served.pipe("go\n");
  assert.ok(Date.now() - from < 30000);
  assert.equal(served.asked.length, 2);
});

test("launch.persist and launch.ownerNotifications", async (t) => {
  const steps = [
    { calls: [["bash", { command: "sleep 2", background: true, name: "svc" }]] },
    { calls: [["bash", { command: "sleep 3" }]] },
    { say: "ok" },
    { say: "ok" },
  ];
  for (const launch of [{}, { persist: true }, { persist: true, ownerNotifications: false }]) {
    const l = await lab(t, steps);
    config(l, { launch });
    await l.pipe("go\nagain\n");
    const told = /the job svc ended/.test(l.asked[3].body.messages.at(-1).content);
    // Under the chat it ends with it and is told; persisted it may be told too.
    assert.equal(told, launch.ownerNotifications !== false, JSON.stringify(launch));
  }
});

test("shellMinimizer.sourceOutlineLevel: cat of a long source file is outlined", async (t) => {
  const long = Array.from(
    { length: 30 },
    (_, k) => `function f${k}() {\n  one();\n  two();\n  three();\n  four${k}();\n}`,
  ).join("\n");
  const short = "function g() {\n  only();\n}\n".repeat(40);
  const { said } = await run(
    t,
    [
      ["bash", { command: "cat long.js" }],
      ["bash", { command: "cat short.js" }],
      ["bash", { command: "cat long.js | head -5" }],
    ],
    undefined,
    (l) => {
      put(l, "long.js", `${long}\n`);
      put(l, "short.js", short);
    },
  );
  assert.match(said[0], /function f29\(\) \{\n… \[lines \d+-\d+\]\n\}/);
  assert.doesNotMatch(said[0], /four0/);
  assert.match(said[0], /\[raw output: .+\]/);
  assert.doesNotMatch(said[1], /…/);
  assert.match(said[2], /four0/);
  const strong = await run(
    t,
    [["bash", { command: "cat short.js" }]],
    { shellMinimizer: { sourceOutlineLevel: "aggressive" } },
    (l) => put(l, "short.js", short),
  );
  assert.match(strong.said[0], /function g\(\) \{\n… \[lines 2-2\]/);
});

test("shellMinimizer.settingsPath: the person's own filters", async (t) => {
  const { said } = await run(
    t,
    [["bash", { command: "printf 'noise 1\\nkeep\\nnoise 2\\n'" }]],
    undefined,
    (l) => {
      const file = join(l.root, "filters.json");
      writeFileSync(file, JSON.stringify({ programs: { printf: { drop: ["^noise"] } } }));
      config(l, { shellMinimizer: { settingsPath: file } });
    },
  );
  assert.match(said[0], /^keep\n\[2 lines left out by your filters\]\n\[raw output: .+\]/);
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

test("pty.notify rings when a command wants the person, unless off", async (t) => {
  for (const [notify, rings] of [
    ["on", true],
    ["off", false],
  ]) {
    const call = { calls: [["bash", { command: "echo ready", pty: true }]] };
    const l = await lab(t, [call, { say: "done" }]);
    config(l, { pty: { notify } });
    const r = await l.type([
      ["› ", "go\r"],
      ["14 out", "\u0004"],
    ]);
    assert.equal(r.code, 0, r.err + r.out);
    assert.equal(r.out.includes("\u001b]9;code agent is waiting"), rings, r.out);
  }
});

test("shellCommandPrefix goes before a command as it runs", async (t) => {
  const { said } = await run(t, [["bash", { command: "sh -c 'echo \"[$MARK]\"'" }]], {
    shellCommandPrefix: { shellCommandPrefix: "MARK=here" },
  });
  assert.match(said[0], /\[here\]/);
});

test("a cell asks a model with completion() and judge()", async (t) => {
  const py = `h = completion('capital of France?', system='Be terse.')
print(h.wait(), h.status, h.done(), h.attempts[0]['outcome'])
print((await completion('two', schema={'type':'object'}))['n'] + 1)
print(judge('the sky is blue', {'q': {'type': 'bool', 'instructions': 'is it blue?'}}))`;
  const js = `const h = completion('hi', { model: 'smol' }); const a = await h.wait(); const [b] = await wait([completion('n', { schema: { type: 'object' } })]); a + b.n + ' ' + await h.status()`;
  const l = await lab(t, [
    { calls: [["eval", { language: "py", code: py }]] },
    { say: "Paris" },
    { say: 'Here:\n```json\n{"n": 2}\n```' },
    { say: '{"q":{"bool":0.9}}' },
    { calls: [["eval", { language: "js", code: js }]] },
    { say: "hello" },
    { say: '{"n": 5}' },
    { say: "done" },
  ]);
  await l.pipe("go\n");
  const said = answers(l);
  assert.match(said[0], /^Paris succeeded True succeeded\n3\n\{'q': \{'bool': 0\.9\}\}/);
  assert.match(said[1], /hello5 succeeded/);
  const asked = l.asked[1].body;
  assert.ok(!asked.tools?.length);
  assert.deepEqual(
    asked.messages.map((m) => m.content),
    ["Be terse.", "capital of France?"],
  );
});

test("a completion() handle is there at once, and can be given up", async (t) => {
  const code = `c = completion('slow')
try: c.wait(1.0)
except TimeoutError: print('not yet', c.status)
print(c.cancel(), c.status, c.done())
try: c.wait()
except RuntimeError as e: print(e)`;
  const late = () => new Promise((r) => setTimeout(r, 5000));
  const l = await lab(t, [
    { calls: [["eval", { language: "py", code }]] },
    { meanwhile: late, say: "late" },
    { say: "done" },
  ]);
  await l.pipe("go\n");
  assert.match(answers(l)[0], /not yet running\nTrue cancelled True\nthe completion was cancelled/);
});

test("judge_batch drains many states and keeps what failed", async (t) => {
  const py = `b = await judge_batch({'a': 'one', 'b': 'two'}, {'q': {'type': 'bool', 'instructions': 'x?'}}, concurrency=1, retries=0)
for key, item in await b.drain(): print(key, item.answers['q']['bool'] if item.answers else 'failed')
print(b.status()['done'], sorted(b.failed()), judge_batch.attach(b.id) is b)`;
  const js = `const b = await judgeBatch(['one', 'two'], { q: { type: 'bool', instructions: 'x?' } }, { concurrency: 1 });
await b.drain(); b.results()['1'].q.bool + ' ' + b.status().total`;
  const l = await lab(t, [
    { calls: [["eval", { language: "py", code: py }]] },
    { say: '{"q":{"bool":0.9}}' },
    { say: "no idea" },
    { calls: [["eval", { language: "js", code: js }]] },
    { say: '{"q":{"bool":0.1}}' },
    { say: '{"q":{"bool":0.2}}' },
    { say: "done" },
  ]);
  await l.pipe("go\n");
  const said = answers(l);
  assert.match(said[0], /a 0\.9\nb failed\n1 \['b'\] True/);
  assert.match(said[1], /0\.2 2/);
});

test("judge_batch judges its states at once", async (t) => {
  const py = `b = await judge_batch({k: k for k in 'abc'}, {'q': {'type': 'bool', 'instructions': 'x?'}}, retries=0)
await b.drain(); print(sorted(b.results()))`;
  let l;
  let together;
  // No answer goes out until all three states have been asked.
  const held = async () => {
    const until = Date.now() + 20_000;
    while (l.asked.length < 4 && Date.now() < until) await new Promise((r) => setTimeout(r, 20));
    together ??= l.asked.length;
  };
  const judged = { meanwhile: held, say: '{"q":{"bool":0.5}}' };
  l = await lab(t, [
    { calls: [["eval", { language: "py", code: py }]] },
    judged,
    judged,
    judged,
    { say: "done" },
  ]);
  await l.pipe("go\n");
  assert.equal(together, 4);
  assert.match(answers(l)[0], /\['a', 'b', 'c'\]/);
});

test("completion() goes down the role's models, and says which it tried", async (t) => {
  const code = `h = completion('x', model='smol')
print(h.wait(), [(a['model'], a['outcome']) for a in h.attempts])`;
  const l = await lab(t, [
    { calls: [["eval", { language: "py", code }]] },
    { status: 400 },
    { say: "two" },
    { say: "done" },
  ]);
  config(l, { modelRoles: { smol: ["m-one", "m-two"] } });
  await l.pipe("go\n");
  assert.match(answers(l)[0], /two \[\('m-one', 'failed'\), \('m-two', 'succeeded'\)\]/);
});

test("a cell still running after 60 s goes on as a job, which wait follows", async (t) => {
  const code = `import time
x = 5
time.sleep(62)
print((await tool.read({'path': 'greet.txt'}))[-6:].strip(), x)`;
  const l = await lab(t, [
    { calls: [["eval", { language: "py", code, timeout: 0 }]] },
    { calls: [["eval", { language: "py", code: "x" }]] },
    { calls: [["wait", {}]] },
    { calls: [["eval", { language: "py", code: "x + 1" }]] },
    { say: "done" },
  ]);
  await l.pipe("go\n");
  const said = answers(l);
  assert.match(said[0], /still running after 60 seconds, as job cells-python/);
  assert.match(said[1], /still running: `wait` for it first/);
  assert.match(said[2], / 5$/);
  assert.equal(said[3], "6");
});

test("diagnostics that come after the wait are told before the next request", async (t) => {
  const l = await lab(t, [
    { calls: [["write", { path: "a.zz", content: "bad\n" }]] },
    { calls: [["bash", { command: "sleep 5" }]] },
    { say: "done" },
  ]);
  const server = join(l.src, "server.mjs");
  // Silent when asked, and it publishes only after 18 s.
  writeFileSync(
    server,
    SERVER.replace(
      'send({ method: "textDocument/publishDiagnostics", params: { uri: doc.uri, diagnostics } });',
      'setTimeout(() => send({ method: "textDocument/publishDiagnostics", params: { uri: doc.uri, diagnostics } }), 18000);',
    ).replace(
      "send({ id: m.id, result: { items: texts[doc.uri] ?? [] } });",
      'send({ id: m.id, error: { code: -32601, message: "no" } });',
    ),
    { mode: 0o755 },
  );
  config(l, { lsp: { zz: { command: "node", args: [server], fileTypes: [".zz"] } } });
  await l.pipe("go\n", "--yolo");
  assert.doesNotMatch(answers(l)[0], /language server says/);
  assert.match(
    JSON.stringify(l.asked[2].body.messages),
    /language server says, late:[^"]*a\.zz:1: error: bad thing/,
  );
});
test("read takes ; lists and endings, and names what it cannot read", async (t) => {
  const read = (path) => ["read", { path }];
  const paths = [
    "one.txt;two.txt",
    "one.txt;nope.txt",
    "deep.txt:1",
    "blob",
    "one.txt:0",
    "one.txt:12-10",
    "one.txt:5+0",
    "pipe",
    "many.txt:raw:3",
  ];
  const { said } = await run(t, paths.map(read), undefined, (l) => {
    put(l, "one.txt", "first\n");
    put(l, "two.txt", "second\n");
    put(l, "many.txt", "l1\nl2\nl3\nl4\n");
    put(l, "blob", "\x00\x01\x02\x03");
    mkdirSync(join(l.src, "sub"));
    put(l, "sub/deep.txt", "down here\n");
    execFileSync("mkfifo", [join(l.src, "pipe")]);
  });
  assert.match(said[0], /## one\.txt[^]*first[^]*## two\.txt[^]*second/);
  assert.match(said[1], /first[^]*## nope\.txt\nFailed: /);
  assert.match(said[2], /resolved to 'sub\/deep\.txt' via suffix match[^]*down here/);
  assert.match(said[3], /blob is a binary file/);
  assert.match(said[4], /Line selector 0 is invalid; lines are 1-indexed/);
  assert.match(said[5], /12-10 is invalid; a range is A-B/);
  assert.match(said[6], /5\+0 is invalid; the count/);
  assert.match(said[7], /it is a FIFO, not a regular file/);
  assert.equal(said[8], "l3\n");
});

test("grep and glob name a missing path, and grep takes a bad pattern literally", async (t) => {
  const { said } = await run(
    t,
    [
      ["grep", { pattern: "x", path: "nope" }],
      ["grep", { pattern: "x", path: "a.js; nope" }],
      ["grep", { pattern: "foo(", regex: true }],
      ["grep", { pattern: "foo(", regex: true, gitignore: false }],
      ["glob", { path: "nope" }],
      ["glob", { path: "a.js; nope" }],
      ["glob", { path: "a.js", limit: 0 }],
    ],
    undefined,
    (l) => put(l, "a.js", "foo(1);\n"),
  );
  assert.match(said[0], /Path not found: nope/);
  assert.match(said[1], /Path not found: nope \(`path` list entries must each exist/);
  for (const k of [2, 3]) assert.match(said[k], /searched for it literally[^]*foo\(1\)/);
  assert.match(said[4], /Path not found: nope/);
  assert.match(said[5], /a\.js[^]*Skipped missing paths: nope/);
  assert.match(said[6], /limit must be a positive integer/);
});

test("todo refuses two tasks of one name and an empty phase", async (t) => {
  const todo = (input) => ["todo", input];
  const { said } = await run(t, [
    todo({ op: "init", items: ["a", "a"] }),
    todo({ op: "init", items: ["a"] }),
    todo({ op: "append", items: ["c", "a"] }),
    todo({ op: "append", phase: "", items: ["d"] }),
    todo({ op: "view" }),
  ]);
  assert.match(said[0], /Duplicate task "a" in init list/);
  assert.match(said[2], /Task "a" already exists/);
  assert.match(said[3], /Missing phase name for append operation/);
  assert.match(said[4], /Remaining items \(1\)/);
});

test("an invalid notify pattern is an error and the command does not start", async (t) => {
  const { l, said } = await run(t, [["bash", { command: "touch ran", notify: "(" }]]);
  assert.match(said[0], /Invalid notify regex: \(/);
  assert.ok(!existsSync(join(l.src, "ran")));
});

test("write makes archive members and refuses what is no file", async (t) => {
  const write = (path, content = "text\n") => ["write", { path, content }];
  const { l, said } = await run(
    t,
    [
      write("a.zip:in/x.txt", "one\n"),
      write("a.zip:in/y.txt", "two\n"),
      write("b.tar.gz:x.txt", "old\n"),
      write("b.tar.gz:./x.txt", "new\n"),
      ["read", { path: "a.zip:in/x.txt" }],
      ["read", { path: "a.zip:in/y.txt" }],
      ["read", { path: "b.tar.gz:x.txt" }],
      write("a.zip:../out"),
      write("c.7z:x"),
      write("foo://bar"),
      write("gone.txt:1-3", ""),
      write("pipe"),
      write("link.tar:way/x"),
    ],
    undefined,
    (l) => {
      execFileSync("mkfifo", [join(l.src, "pipe")]);
      mkdirSync(join(l.src, "kept"));
      symlinkSync("../kept", join(l.src, "way"));
      execFileSync("tar", ["-cf", "link.tar", "way"], { cwd: l.src });
    },
  );
  assert.equal(said[1], "wrote a.zip:in/y.txt");
  assert.match(said[4], /one/);
  assert.match(said[5], /two/);
  assert.match(said[6], /new/);
  assert.match(said[7], /cannot contain '\.\.'/);
  assert.match(said[8], /a \.7z archive cannot be written/);
  assert.match(said[9], /foo:\/\/ cannot be written/);
  assert.match(said[10], /looks like something to `read`/);
  assert.match(said[11], /it is a FIFO/);
  assert.match(said[12], /way is a link inside the archive/);
  for (const name of ["out", "c.7z:x", "foo:", "gone.txt:1-3", "kept/x"])
    assert.ok(!existsSync(join(l.src, name)), name);
});

test("the forges and ast_grep are off until the settings ask for them", async (t) => {
  const { l, said } = await run(t, [
    ["github", { op: "repo_view" }],
    ["gitlab", { op: "repo_view" }],
    ["ast_grep", { pat: "x" }],
  ]);
  for (const one of said) assert.match(one, /switched off/);
  assert.ok(!offered(l).some((f) => f.name === "ast_grep"));
});

test("read.lineNumbers false leaves the numbers out", async (t) => {
  const { said } = await run(
    t,
    [["read", { path: "a.txt" }]],
    { read: { lineNumbers: false } },
    (l) => put(l, "a.txt", "alpha\nbeta\n"),
  );
  assert.equal(said[0], "alpha\nbeta\n");
});

test("read.summarize.prose folds prose, which is whole without it", async (t) => {
  const prose = "# Title\n" + "A part:\n  one\n  two\n  three\n  four\n  five\n".repeat(30);
  const calls = [["read", { path: "doc.md" }]];
  const setup = (l) => put(l, "doc.md", prose);
  const plain = await run(t, calls, undefined, setup);
  assert.doesNotMatch(plain.said[0], /ln elided/);
  const folded = await run(t, calls, { read: { summarize: { prose: true } } }, setup);
  assert.match(folded.said[0], /ln elided/);
});

test("lsp.diagnosticsDeduplicate says a fault once, and every time when false", async (t) => {
  const write = (content) => ["write", { path: "a.zz", content }];
  for (const once of [true, false]) {
    const calls = [write("bad\n"), write("bad\nmore\n")];
    const l = await lab(t, [...calls.map((c) => ({ calls: [c] })), { say: "done" }]);
    const server = join(l.src, "server.mjs");
    writeFileSync(server, SERVER, { mode: 0o755 });
    config(l, {
      lsp: {
        ...(once ? {} : { diagnosticsDeduplicate: false }),
        zz: { command: "node", args: [server], fileTypes: [".zz"] },
      },
    });
    await l.pipe("go\n");
    const said = answers(l);
    assert.match(said[0], /bad thing/);
    assert.equal(/bad thing/.test(said[1]), !once, said[1]);
  }
});

test("ast_grep names a missing path", async (t) => {
  const { said } = await run(t, [["ast_grep", { pat: "x", path: "nope" }]], {
    astGrep: { enabled: true },
  });
  assert.match(said[0], /Path not found: nope/);
});

test("async.widgets draws figures from a job's output, by rules it asks for once", async (t) => {
  const spec = {
    rules: ["step (?P<done>\\d+)/(?P<of>\\d+)"],
    blocks: [{ kind: "meter", title: "Steps", field: "done", totalField: "of" }],
  };
  const l = await lab(t, [
    {
      calls: [["bash", { command: "echo step 1/4; echo step 2/4; sleep 40", background: true }]],
    },
    { calls: [["job", { action: "wait", name: "job-1", seconds: 17 }]] },
    { say: JSON.stringify(spec) },
    { say: "done" },
  ]);
  config(l, { async: { widgets: true }, modelRoles: { widget: "drawer" } });
  const r = await l.pipe("go\n/jobs\n");
  assert.match(r.out + r.err, /Steps: █+░+ 2\/4/);
  assert.deepEqual(
    l.asked.map((a) => a.body.model).filter((m) => m === "drawer"),
    ["drawer"],
  );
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

test("pack add --json says what is there, and browser-relay sync keeps the token", async (t) => {
  const l = await lab(t, []);
  const pack = join(l.root, "mypack");
  mkdirSync(join(pack, "commands"), { recursive: true });
  writeFileSync(join(pack, "commands", "hi.md"), "Say hi.\n");
  const run = (...words) =>
    execFileSync(BIN, words, {
      env: l.env,
      encoding: "utf8",
    });
  const added = JSON.parse(run("pack", "add", pack, "--json").trim().split("\n").at(-1));
  assert.equal(added[0].name, "mypack");

  const relay = join(l.root, "relay");
  run("browser-relay", "install", "--dir", relay);
  const token = () => readFileSync(join(relay, "token"), "utf8");
  const before = token();
  unlinkSync(join(relay, "extension", "background.js"));
  run("browser-relay", "sync", "--dir", relay);
  assert.ok(existsSync(join(relay, "extension", "background.js")));
  assert.equal(token(), before);
});

test("find asks its judge sixteen requests at once, and stops at find.timeoutMs", async (t) => {
  const many = async (config_, reply) => {
    let now = 0;
    let most = 0;
    const step = (body) => {
      const asked = body.messages.at(-1).content;
      if (!asked.startsWith("For each numbered")) return { say: "done" };
      now += 1;
      most = Math.max(most, now);
      const meanwhile = async () => {
        await reply(asked);
        now -= 1;
      };
      return {
        ...judge(
          () => 0.9,
          () => 0.9,
          () => 0.9,
        )(body),
        meanwhile,
      };
    };
    const call = { calls: [["find", { query: "the backoff", grep_keywords: ["backoff"] }]] };
    const l = await lab(t, [call, ...Array(25).fill(step)]);
    config(l, { find: { enabled: "on", ...config_ } });
    for (let k = 0; k < 20; k += 1) put(l, `f${k}.js`, `// backoff ${k}\n`);
    await l.pipe("go\n");
    return { said: answers(l)[0], most };
  };
  const slow = () => new Promise((r) => setTimeout(r, 700));
  const all = await many({}, slow);
  assert.equal(all.most, 16, all.said);
  assert.match(all.said, /^20 hits for/);
  assert.match(all.said, /22 requests\]$/);
  // The names and sketches are answered; the passages never are.
  const never = (asked) =>
    asked.startsWith("For each numbered passage") ? new Promise(() => {}) : Promise.resolve();
  const late = await many({ timeoutMs: 4000 }, never);
  assert.match(late.said, /^no hits for "the backoff" \(τ 0\.2\); these lines have the words/);
  assert.match(late.said, /f0\.js:1-1 {2}L1\| \/\/ backoff 0/);
  assert.match(late.said, /stopped by find\.timeoutMs while judging passages\]$/);
});

test("magic mode's model searches and reads, and may not leave a file unparsable", async (t) => {
  const answer = (x) => ({ say: JSON.stringify(x) });
  const edit = (old_string, new_string) => answer({ edits: [{ old_string, new_string }] });
  const l = await lab(t, [
    { calls: [["edit", { input: "# a.json\nSet n to 2.\n# b.json\nBreak it.\n" }]] },
    answer({ search: '"n"' }),
    answer({ read: [1, 2] }),
    edit('"n": 1', '"n": 2,'),
    edit('"n": 2,', '"n": 2'),
    edit("{", "{{"),
    answer({}),
    answer({ declined: "cannot" }),
    { say: "done" },
  ]);
  config(l, { edit: { mode: "magic" } });
  put(l, "a.json", '{\n  "n": 1\n}\n');
  put(l, "b.json", '{\n  "m": 1\n}\n');
  await l.pipe("go\n");
  const last = (k) => l.asked[k].body.messages.at(-1).content;
  assert.equal(last(2), '2|   "n": 1\n');
  assert.equal(last(3), '1| {\n2|   "n": 1\n');
  assert.match(last(4), /no longer parse/);
  assert.equal(file(l, "a.json"), '{\n  "n": 2\n}\n');
  assert.equal(file(l, "b.json"), '{\n  "m": 1\n}\n');
  assert.match(answers(l)[0], /\[b\.json\] not applied: declined: cannot/);
});

test("write takes a database row as JSON5", async (t) => {
  const content = `// a new one
    {name: 'ann "a" o\\'neil', /* kept */ note: "it's, }", n: 3, ok: true,}`;
  const { l, said } = await run(t, [["write", { path: "d.db:people", content }]], undefined, (l) =>
    execFileSync("sqlite3", ["d.db", "create table people(name text, note text, n int, ok int)"], {
      cwd: l.src,
    }),
  );
  assert.equal(said[0], "1 row changed");
  const rows = execFileSync("sqlite3", ["d.db", "select name, note, n, ok from people"], {
    cwd: l.src,
    encoding: "utf8",
  });
  assert.equal(rows, "ann \"a\" o'neil|it's, }|3|1\n");
});

test("apply_patch sections see earlier ones, and a move writes over nothing", async (t) => {
  const patch = (body) => ["edit", { input: `*** Begin Patch\n${body}\n*** End Patch` }];
  const update = (from, to) => `*** Update File: a.txt\n@@\n-${from}\n+${to}`;
  const { l, said } = await run(
    t,
    [
      patch("*** Update File: a.txt\n*** Move to: b.txt"),
      patch("*** Update File: a.txt"),
      patch(`${update("one", "1")}\n${update("two", "2")}`),
      patch("*** Delete File: b.txt\n*** Add File: c.txt\n+again"),
      ["write", { path: "local://m.txt", content: "m\n" }],
      patch("*** Delete File: local://m.txt"),
    ],
    { edit: { mode: "apply_patch" } },
    (l) => {
      put(l, "a.txt", "one\ntwo\n");
      put(l, "b.txt", "bee\n");
    },
  );
  assert.match(said[0], /b\.txt is there already; a move does not write over it/);
  assert.match(said[1], /changes nothing/);
  assert.equal(file(l, "a.txt"), "1\n2\n");
  assert.match(said[5], /removed local:\/\/m\.txt/);
  assert.equal(file(l, "c.txt"), "again\n");
});

test("edit reaches local:// files and names what it cannot edit", async (t) => {
  const edit = (path) => ["edit", { path, old: "hey", new: "ho" }];
  const { said } = await run(
    t,
    [
      ["write", { path: "local://n.txt", content: "hey\n" }],
      edit("local://n.txt"),
      ["read", { path: "local://n.txt" }],
      edit("pipe"),
      edit("skill://x"),
    ],
    { edit: { mode: "replace" } },
    (l) => execFileSync("mkfifo", [join(l.src, "pipe")]),
  );
  assert.match(said[1], /changed local:\/\/n\.txt/);
  assert.match(said[2], /ho/);
  assert.match(said[3], /Cannot edit 'pipe': it is a FIFO/);
  assert.match(said[4], /only local:\/\/ is a file/);
});

test("edit.mode none keeps bash even where bash is switched off", async (t) => {
  const { l, said } = await run(t, [["bash", { command: "echo here" }]], {
    edit: { mode: "none" },
    bash: { enabled: false },
  });
  assert.match(said[0], /^here$/m);
  assert.ok(!offered(l).some((f) => f.name === "edit"));
});

test("lsp previews, counts occurrences, takes a glob and checks a move first", async (t) => {
  const lsp = (args) => ["lsp", args];
  let server;
  const { l, said } = await run(
    t,
    [
      lsp({ action: "rename_file", path: "a.zz", to: "user.zz" }),
      lsp({ action: "rename_file", path: "no.zz", to: "d.zz" }),
      lsp({ action: "rename_file", file: "a.zz", new_name: "d.zz", apply: false }),
      lsp({ action: "rename", file: "a.zz", symbol: "bad#2", new_name: "new", apply: false }),
      lsp({ action: "rename", path: "a.zz", symbol: "bad#3", to: "new" }),
      lsp({ action: "diagnostics", path: "*.zz" }),
    ],
    { lsp: { zz: { command: "node", args: ["server.mjs"], fileTypes: [".zz"] } } },
    (l) => {
      server = join(l.src, "server.mjs");
      writeFileSync(server, SERVER, { mode: 0o755 });
      put(l, "a.zz", "bad bad\n");
      put(l, "user.zz", "old\n");
    },
  );
  assert.match(said[0], /user\.zz is there already; nothing was changed/);
  assert.match(said[1], /no\.zz is not there; nothing was changed/);
  assert.match(said[2], /rename preview, nothing changed: a\.zz to d\.zz\nuser\.zz: 1 edits/);
  assert.match(said[3], /rename preview, nothing changed:\na\.zz: 1 edits/);
  assert.match(said[4], /bad#3 is not in a\.zz/);
  assert.equal(said[5], "a.zz:1: error: bad thing\nuser.zz: nothing is wrong");
  assert.equal(file(l, "user.zz"), "old\n");
  assert.equal(file(l, "a.zz"), "bad bad\n");
});

test("eval keeps what an awaiting cell declares, refuses input(), and works after a timeout", async (t) => {
  const py = (code, more) => ["eval", { language: "py", code, ...more }];
  const js = (code) => ["eval", { language: "js", code }];
  const { said } = await run(t, [
    js(
      "const a = await Promise.resolve(2);\nconst { b, c: d } = { b: 3, c: 4 };\nfunction e() { return 5 }\na",
    ),
    js("[a, b, d, e()].join()"),
    py("input()"),
    py("import time\ntime.sleep(5)", { timeout: 1 }),
    py("1 + 1"),
  ]);
  assert.equal(said[0], "2");
  assert.equal(said[1], "2,3,4,5");
  assert.match(said[2], /cannot read from the keyboard/);
  assert.match(said[3], /stopped after 1 seconds/);
  assert.equal(said[4], "2");
});
