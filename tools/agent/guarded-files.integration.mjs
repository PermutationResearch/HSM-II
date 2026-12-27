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
