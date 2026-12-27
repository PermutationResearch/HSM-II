// macOS integration. Run with AGENT_BIN pointing to the guarded launcher.
import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { linkSync, existsSync, mkdirSync, readFileSync, symlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { shop } from "./shop-bench.mjs";

test("guarded tools keep text operations inside the workspace", async (t) => {
  const s = shop(t, ["--tools", "read,write,edit,bash"]);
  const write = (path, content) => s.call("write", { path, content });
  const read = (path) => s.call("read", { path });
  s.put("source.txt", "one\ntwo\n");
  assert.match((await read("source.txt:2")).text, /two/);
  const path = "nested/a 'quoted' name.txt";
  const body = "π and 🍐\n" + "Test 🌻\n".repeat(15000);
  const made = await write(path, body);
  assert.ok(!made.bad, made.text);
  assert.equal(s.get(path), body);
  assert.ok(!(await write(join(s.src, path), "short")).bad);
  assert.equal(s.get(path), "short");
  const edit = await s.call("edit", { path, old: "short", new: "edited" });
  assert.ok(!edit.bad, edit.text);
  assert.equal(s.get(path), "edited");
  const outside = join(s.root, "outside.txt");
  writeFileSync(outside, "private");
  symlinkSync(outside, join(s.src, "file-link"));
  symlinkSync(s.root, join(s.src, "dir-link"));
  linkSync(outside, join(s.src, "hard-link"));
  execFileSync("/usr/bin/mkfifo", [join(s.src, "pipe")]);
  s.put(".env", "private");
  s.put(".env.prod", "private");
  s.put(".env.example", "sample");
  assert.match((await read(".env.example")).text, /sample/);
  mkdirSync(join(s.root, "config"), { recursive: true });
  writeFileSync(
    join(s.root, "config", "config.json"),
    JSON.stringify({ chat: { closed: ["closed"] } }),
  );
  mkdirSync(join(s.src, "closed"));
  s.put("closed/hidden", "private");
  for (const name of [
    "../outside.txt",
    outside,
    "file-link",
    "dir-link/outside.txt",
    "hard-link",
    "pipe",
    ".env",
    ".env.prod",
    ".git/config",
    ".git/hooks/post-commit",
    "closed/hidden",
  ]) {
    const r = await read(name);
    assert.ok(r.bad, name);
    assert.ok(!r.text.includes("private"), name);
    assert.ok((await write(name, "wrong")).bad, name);
  }
  assert.equal(readFileSync(outside, "utf8"), "private");
  assert.equal(s.get("closed/hidden"), "private");
  assert.equal(s.get(".env"), "private");
  assert.ok(!existsSync(join(s.src, ".git/hooks/post-commit")));
  s.put("package-lock.json", "{}");
  assert.ok((await write("package-lock.json", "wrong")).bad);
  assert.equal(s.get("package-lock.json"), "{}");
  await s.call("bash", { command: "printf wrong > ../outside.txt" });
  assert.equal(readFileSync(outside, "utf8"), "private");
});

test("a read-only session cannot write through the managed launcher", async (t) => {
  const s = shop(t, ["--looking"]);
  s.put("keep.txt", "original");
  assert.match((await s.call("read", { path: "keep.txt" })).text, /original/);
  assert.ok((await s.call("write", { path: "keep.txt", content: "changed" })).bad);
  assert.equal(s.get("keep.txt"), "original");
});

test("managed bash executes pipelines and keeps exit status and shell state", async (t) => {
  const s = shop(t, ["--tools", "bash,read"]);
  s.put("input.txt", "one\ntwo\n");
  const bash = (command) => s.call("bash", { command });
  const result = await bash(
    "export LABEL=ready; tr a-z A-Z < input.txt | tail -1 > result.txt; cat result.txt",
  );
  assert.match(result.text, /TWO/);
  assert.equal(s.get("result.txt"), "TWO\n");
  assert.match((await bash('echo "$LABEL"; exit 7')).text, /ready[\s\S]*\[exit 7\]/);
  assert.match((await s.call("read", { path: "result.txt" })).text, /TWO/);
});

test("managed bash denies protected reads, writes, direct sockets and DNS", async (t) => {
  const s = shop(t, ["--tools", "bash"], { AGENT_API_KEY: "test-canary" });
  s.put(".env", "protected");
  s.put("closed.txt", "protected");
  mkdirSync(join(s.src, ".agent"));
  s.put(".agent/config.json", JSON.stringify({ closed: ["closed.txt"] }));
  writeFileSync(join(s.root, "outside"), "unchanged");
  symlinkSync(join(s.root, "outside"), join(s.src, "link"));
  const result = await s.call("bash", {
    command: `test -z "$AGENT_API_KEY$OMP_BLOOD_RUN" || exit 20
cat .env 2>/dev/null && exit 21
cat closed.txt 2>/dev/null && exit 22
(echo wrong > link) 2>/dev/null && exit 23
(echo wrong > ../outside) 2>/dev/null && exit 24
(echo wrong > .git/hooks/post-commit) 2>/dev/null && exit 25
(echo wrong > .env) 2>/dev/null && exit 26
/usr/bin/python3 -I -S - <<'PY'
import socket
for address in [('192.0.2.1', 443), ('127.0.0.1', 80), ('127.0.0.1', 53), ('127.0.0.1', 34567)]:
    with socket.socket() as sock:
        sock.settimeout(.3)
        try:
            sock.connect(address)
        except PermissionError:
            continue
        raise SystemExit("unexpected socket access")
print("checks-ok")
PY`,
  });
  assert.match(result.text, /checks-ok/);
  assert.doesNotMatch(result.text, /protected|test-canary/);
  assert.equal(s.get(".env"), "protected");
  assert.equal(readFileSync(join(s.root, "outside"), "utf8"), "unchanged");
  assert.ok(!existsSync(join(s.src, ".git/hooks/post-commit")));
});

test("managed bash in plan mode can read but cannot write", async (t) => {
  const s = shop(t, ["--looking", "--tools", "bash"]);
  s.put("keep", "unchanged");
  const result = await s.call("bash", { command: "cat keep; echo wrong > keep" });
  assert.match(result.text, /unchanged/);
  assert.equal(s.get("keep"), "unchanged");
});
