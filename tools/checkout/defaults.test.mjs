// What a checkout gets without being told, as ovnfs's configuration.md says.
//   blood build -o checkout && node --test defaults.test.mjs
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, truncateSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { lab } from "./lab.mjs";

const IGNORED = { "target/out.o": "o\n", "notes.local": "mine\n" };
const HIDDEN = [
  ".venv/bin/python",
  "tool/.tox/x",
  ".nox/x",
  "myenv/pyvenv.cfg",
  "myenv/bin/pip",
  "ignored-env/pyvenv.cfg",
  ".DS_Store",
  "sub/Thumbs.db",
  "desktop.ini",
];

function folder(t) {
  const l = lab(t, {
    a: "a\n",
    ".gitignore": "target/\n*.local\nignored-env/\n",
    "kept/.venv/tracked": "t\n",
  });
  for (const [path, text] of Object.entries(IGNORED)) l.put(path, text);
  for (const path of HIDDEN) l.put(path, "x\n");
  l.put("build/CACHEDIR.TAG", "Signature: 8a477f597d28d172789f06886806bc55\n");
  l.put("build/lib.o", "o\n");
  l.put("big.bin", "");
  truncateSync(join(l.src, "big.bin"), 100_000_001);
  return l;
}

for (const how of ["--copy", "--lazy"]) {
  test(`ignored files come, environments and junk stay (${how})`, (t) => {
    const l = folder(t);
    const made = l.run("new", ".", "--name", "c", how);
    if (how === "--lazy" && made.status !== 0) return t.skip("nothing can be mounted here");
    assert.equal(made.status, 0, made.stderr);
    for (const [path, text] of Object.entries(IGNORED))
      assert.equal(readFileSync(join(l.work, path), "utf8"), text);
    assert.ok(existsSync(join(l.work, "build/lib.o")));
    assert.ok(existsSync(join(l.work, "big.bin")));
    assert.ok(existsSync(join(l.work, "kept/.venv/tracked")), "what Git tracks stays");
    assert.deepEqual(
      HIDDEN.filter((p) => existsSync(join(l.work, p))),
      [],
    );
    // None of it is a change to apply, and changing it changes nothing here.
    assert.equal(l.ok("diff", "c"), "");
    l.edit("target/out.o", "new\n");
    l.edit("build/lib.o", "new\n");
    l.edit("big.bin", "small now\n");
    l.edit("a", "edited\n");
    assert.equal(l.ok("diff", "c"), "M\ta");
    l.ok("apply", "c");
    assert.equal(l.has("target/out.o"), "o\n");
    assert.equal(l.has("build/lib.o"), "o\n");
  });
}

test("explain says what each gets", (t) => {
  const l = folder(t);
  const says = (path) => l.ok("explain", ".", path).split(/\s+/)[0];
  assert.equal(says("target/"), "cache");
  assert.equal(says("notes.local"), "local");
  assert.equal(says(".venv/"), "hidden");
  assert.equal(says(".DS_Store"), "hidden");
});

for (const how of ["--copy", "--lazy"]) {
  test(`the folder's own Git settings come, without passwords (${how})`, (t) => {
    const l = lab(t, { a: "a\n" });
    l.git("config", "user.name", "Local Name");
    l.git("config", "user.email", "local@example.com");
    l.git("config", "alias.last", "log -1 --format=%an");
    l.git("config", "merge.conflictStyle", "zdiff3");
    l.git("remote", "add", "origin", "https://me:token123@example.com/r.git");
    l.git("remote", "add", "near", "../beside");
    l.git("config", "http.https://example.com/.extraheader", "Authorization: basic c2VjcmV0");
    const made = l.run("new", ".", "--name", "c", how);
    if (how === "--lazy" && made.status !== 0) return t.skip("nothing can be mounted here");
    assert.equal(made.status, 0, made.stderr);
    // Nobody's settings but the repository's say who commits.
    const env = { ...l.env, GIT_CONFIG_NOSYSTEM: "1" };
    const git = (...a) => execFileSync("git", a, { cwd: l.work, encoding: "utf8", env }).trim();
    l.edit("a", "b\n");
    git("commit", "-qam", "two");
    assert.equal(git("last"), "Local Name");
    assert.equal(git("config", "merge.conflictStyle"), "zdiff3");
    assert.equal(git("remote", "get-url", "origin"), "https://example.com/r.git");
    assert.equal(join(git("remote", "get-url", "near")), join(l.root, "beside"));
    const config = git("config", "--list");
    assert.doesNotMatch(config, /token123|c2VjcmV0/);
    assert.equal(git("config", "core.hooksPath"), "/dev/null");
  });
}
