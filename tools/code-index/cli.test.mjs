// Drives the built program from outside. CODE_INDEX_BIN picks another binary.
import assert from "node:assert/strict";
import { execFile, spawn, spawnSync } from "node:child_process";
import {
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { setTimeout as sleep } from "node:timers/promises";
import { DatabaseSync } from "node:sqlite";
import { promisify } from "node:util";

const bin = process.env.CODE_INDEX_BIN ?? join(import.meta.dirname, "code-index");

function fixture(t, files) {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "code-index-")));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const root = join(dir, "checkout");
  const write = (path, text) => {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    writeFileSync(join(root, path), text);
  };
  mkdirSync(root);
  for (const [path, text] of Object.entries(files)) write(path, text);
  const args = ["--root", root, "--db", join(dir, "state", "index.sqlite")];
  const run = (...rest) => spawnSync(bin, [...args, ...rest], { encoding: "utf8" });
  return { dir, root, write, args, run };
}

test("an agent can search and grep over MCP", (t) => {
  const f = fixture(t, {
    "src/a.rs": "fn say_hello() {}\n",
    "long.txt": `${"é".repeat(900)}needle\n`,
  });
  writeFileSync(join(f.dir, "secret.txt"), "outside marker");
  const call = (id, name, args) => ({
    jsonrpc: "2.0",
    id,
    method: "tools/call",
    params: { name, arguments: args },
  });
  const requests = [
    { jsonrpc: "2.0", id: 0, method: "initialize", params: {} },
    { jsonrpc: "2.0", method: "notifications/initialized" },
    { jsonrpc: "2.0", id: "one", method: "tools/list" },
    call(2, "code_search", { query: "hello" }),
    call(3, "code_grep", { pattern: "say_" }),
    call(4, "code_grep", { pattern: "marker", path: "../" }),
    call(5, "code_grep", { pattern: "marker", path: f.dir }),
    call(6, "code_index_status", {}),
    call(7, "code_grep", { pattern: "needle" }),
    call(8, "code_grep", {}),
    { jsonrpc: "2.0", id: 9, method: "nothing" },
  ];
  const input = `${requests.map((r) => JSON.stringify(r)).join("\n")}\nnot json`;
  const out = spawnSync(bin, [...f.args, "mcp"], { input, encoding: "utf8" });
  assert.equal(out.status, 0, out.stderr);
  const replies = out.stdout
    .trim()
    .split("\n")
    .map((line) => JSON.parse(line));
  assert.equal(replies.length, 11, "the notification gets no reply");
  assert.equal(replies[0].result.protocolVersion, "2025-06-18");
  assert.equal(replies[1].id, "one");
  assert.equal(replies[1].result.tools.length, 3);
  const text = (i) => replies[i].result.content[0].text;
  assert.match(text(2), /src\/a\.rs:1-1/);
  assert.equal(text(3), "src/a.rs:1: fn say_hello() {}\n");
  for (const i of [4, 5, 8]) {
    assert.equal(replies[i].result.isError, true, text(i));
    assert.doesNotMatch(text(i), /outside marker/);
  }
  assert.match(text(6), /"files": 2/);
  assert.equal(text(7), `long.txt:1: ${"é".repeat(400)}\n`, "long lines are cut");
  assert.equal(replies[9].error.code, -32601);
  assert.equal(replies[10].error.code, -32700);
});

test("searching does not wait for a writer when nothing changed", (t) => {
  const f = fixture(t, { "a.rs": "fn say_hello() {}\n" });
  assert.equal(f.run("sync").status, 0);
  const writer = new DatabaseSync(join(f.dir, "state", "index.sqlite"));
  t.after(() => writer.close());
  writer.exec("BEGIN IMMEDIATE");
  const options = { encoding: "utf8", timeout: 10_000 };
  for (const words of [
    ["grep", "say_"],
    ["search", "--mode", "keyword", "hello"],
  ]) {
    const out = spawnSync(bin, [...f.args, ...words], options);
    assert.equal(out.status, 0, `${words[0]}: ${out.stderr || "timed out"}`);
    assert.match(out.stdout, /a\.rs/);
  }
});

test("the index is private and holds no source line", (t) => {
  const line = "let extraordinary_marker = compute_something_unusual(41, 42);";
  const f = fixture(t, { "a.rs": `fn a() {\n    ${line}\n}\n` });
  assert.equal(f.run("sync").status, 0);
  const state = join(f.dir, "state");
  assert.equal(statSync(state).mode & 0o077, 0, "folder is readable by others");
  for (const name of readdirSync(state)) {
    assert.ok(!readFileSync(join(state, name)).includes(line), `source line found in ${name}`);
    assert.equal(statSync(join(state, name)).mode & 0o077, 0, `${name} is readable by others`);
  }
});

test("concurrent first syncs leave one clean index", async (t) => {
  // Several rounds, because the first openers of a new file collide only sometimes.
  for (let round = 0; round < 8; round++) {
    const f = fixture(
      t,
      Object.fromEntries(
        Array.from({ length: 10 }, (_, i) => [`f${i}.rs`, `fn shared_${i}() {}\n`]),
      ),
    );
    await Promise.all(
      Array.from({ length: 6 }, () => promisify(execFile)(bin, [...f.args, "sync"])),
    );
    const status = JSON.parse(f.run("status").stdout);
    assert.deepEqual([status.files, status.chunks], [10, 10]);
  }
});

test("watch picks up an edit", async (t) => {
  const f = fixture(t, { "a.rs": "fn first() {}\n" });
  const watcher = spawn(bin, [...f.args, "watch", "--interval-secs", "1"], { stdio: "ignore" });
  t.after(() => watcher.kill());
  const changedFrom = async (before) => {
    for (const end = Date.now() + 20_000; Date.now() < end; await sleep(50)) {
      const out = f.run("status").stdout;
      const hash = out.startsWith("{") ? JSON.parse(out).root_hash : "";
      if (hash && hash !== before) return hash;
    }
    return null;
  };
  const first = await changedFrom("");
  assert.ok(first, "never indexed");
  f.write("a.rs", "fn second() {}\n");
  assert.ok(await changedFrom(first), "edit never indexed");
});

test("commands print what scripts rely on", (t) => {
  const f = fixture(t, { "a.rs": "fn alpha() {}\n", "b/c.rs": "fn beta() {}\n" });
  assert.equal(f.run("status").stdout, `not indexed: ${f.root}\n`);
  assert.equal(f.run("sync").stdout, "2 files; 2 updated, 0 removed\n");
  assert.equal(
    f.run("grep", "-e", "alpha|beta").stdout,
    "a.rs:1:fn alpha() {}\nb/c.rs:1:fn beta() {}\n",
  );
  assert.equal(f.run("grep", "fn", "--path", "b").stdout, "b/c.rs:1:fn beta() {}\n");
  assert.equal(f.run("grep", "fn", "--limit", "1").stdout, "a.rs:1:fn alpha() {}\n");
  assert.equal(f.run("grep", "--", "-e").stdout, "");
  assert.equal(f.run("search", "alpha", "--mode", "keyword").stdout, "a.rs:1-1  [keyword]\n");
  const found = JSON.parse(f.run("search", "alpha", "--mode", "keyword", "--json").stdout);
  assert.deepEqual(Object.keys(found), ["hits", "note"]);
  assert.deepEqual(Object.keys(found.hits[0]), [
    "path",
    "start_line",
    "end_line",
    "score",
    "signals",
    "text",
  ]);
  // The checkout may also be named after the command.
  const after = spawnSync(bin, ["status", ...f.args], { encoding: "utf8" });
  assert.equal(JSON.parse(after.stdout).files, 2);
  const bad = f.run("grep", "-e", "(");
  assert.notEqual(bad.status, 0);
  assert.match(bad.stderr, /Error: /);
  assert.equal(f.run("remove").stdout, `forgot ${f.root}\n`);
  assert.equal(f.run("status").stdout, `not indexed: ${f.root}\n`);
});

test("Company OS search scopes results and sees edits without an explicit sync", (t) => {
  const f = fixture(t, { "src/a.rs": "fn before() {}\n", "other/b.rs": "fn after() {}\n" });
  assert.equal(f.run("sync").status, 0);
  f.write("src/a.rs", "fn after() {}\n");
  // Match run_code_index in src/company_os/colgrep_bridge.rs, including the option terminator.
  const result = f.run("search", "--json", "--limit", "5", "--path", "src", "--", "after");
  assert.equal(result.status, 0, result.stderr);
  const { hits } = JSON.parse(result.stdout);
  assert.deepEqual(
    hits.map(({ path, start_line, end_line }) => [path, start_line, end_line]),
    [["src/a.rs", 1, 1]],
  );
  assert.match(hits[0].text, /fn after/);
});
