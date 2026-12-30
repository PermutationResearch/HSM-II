// `new --copy --backend`: each way of copying gives the same files, a whole-tree
// method brings no secret either, and what a disk cannot do falls back.
import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { delimiter, join } from "node:path";
import { test } from "node:test";

import { BIN, lab } from "./lab.mjs";

const files = { "a.txt": "one\n", "d/b.txt": "two\n", ".gitignore": ".env\nbuilt/\n" };
const ignored = (put) => {
  put(".env", "KEY=1\n");
  put("built/out", "x\n");
  put("built/.env", "KEY=2\n");
  put("new.txt", "not yet added\n");
};
const checkCopy = (l, at) => {
  for (const [path, text] of [
    ["a.txt", "one\n"],
    ["d/b.txt", "two\n"],
    ["new.txt", "not yet added\n"],
    // Ignored files come along, as in every checkout.
    ["built/out", "x\n"],
  ])
    assert.equal(readFileSync(join(at, path), "utf8"), text, path);
  for (const path of [".env", "built/.env"])
    assert.ok(!existsSync(join(at, path)), `${path} was handed over`);
  assert.equal(l.ok("diff", "c"), "");
};

/** A program on the PATH that notes what it was asked, then does `script`. */
const standIn = (l, name, script) => {
  const bin = join(l.root, "bin");
  mkdirSync(bin, { recursive: true });
  const text = `#!/bin/sh\necho "$*" >>"${l.root}/${name}.log"\n${script}\n`;
  writeFileSync(join(bin, name), text, { mode: 0o755 });
  l.env.PATH = `${bin}${delimiter}${l.env.PATH}`;
};

test("every backend copies the files, and no secret", (t) => {
  for (const how of ["apfs", "reflink", "btrfs", "zfs", "rcopy"]) {
    const l = lab(t, files);
    ignored(l.put);
    l.ok("new", ".", "--name", "c", "--copy", "--backend", how);
    checkCopy(l, l.work);
    l.edit("a.txt", "changed\n");
    assert.equal(readFileSync(join(l.src, "a.txt"), "utf8"), "one\n", how);
    assert.equal(l.ok("diff", "c"), "M\ta.txt", how);
    l.ok("rm", "c", "--force");
  }
});

test("--backend goes with --copy and names one of the ways", (t) => {
  const l = lab(t, files);
  assert.match(l.run("new", ".", "--backend", "zfs").stderr, /give both/);
  assert.match(l.run("new", ".", "--copy", "--backend", "magic").stderr, /apfs, reflink/);
});

// The test machine's kernel has no zfs: a stand-in that keeps to the commands used.
test("zfs: a dataset is cloned from a snapshot, and destroyed with the checkout", (t) => {
  const l = lab(t, files);
  ignored(l.put);
  standIn(
    l,
    "zfs",
    `case "$1" in
  list) printf 'tank/src\\t%s\\n' "${l.src}" ;;
  clone) dest=\${3#mountpoint=}; mkdir -p "$(dirname "$dest")" && cp -a "${l.src}" "$dest" ;;
esac`,
  );
  l.ok("new", ".", "--name", "c", "--copy", "--backend", "zfs");
  checkCopy(l, l.work);
  l.ok("rm", "c", "--force");
  assert.ok(!existsSync(l.work));
  const log = readFileSync(join(l.root, "zfs.log"), "utf8");
  const [, snapshot] = log.match(/^snapshot (tank\/src@checkout-c-\d+)$/m);
  const [, clone] = log.match(/^clone .* (tank\/checkout-c-\d+)$/m);
  assert.ok(log.includes(`destroy ${clone}\ndestroy ${snapshot}\n`), log);
});

// Nor btrfs: a stand-in for the one command used.
test("btrfs: a subvolume is copied by a snapshot, without its secrets", (t) => {
  const l = lab(t, files);
  ignored(l.put);
  standIn(
    l,
    "btrfs",
    `[ "$1 $2" = "subvolume snapshot" ] && mkdir -p "$(dirname "$4")" && cp -a "$3" "$4"`,
  );
  l.ok("new", ".", "--name", "c", "--copy", "--backend", "btrfs");
  checkCopy(l, l.work);
  assert.match(readFileSync(join(l.root, "btrfs.log"), "utf8"), /^subvolume snapshot /);
  l.ok("rm", "c", "--force");
  assert.ok(!existsSync(l.work));
});

test("a snapshot of a folder without Git has no secrets either", (t) => {
  const l = lab(t, files);
  ignored(l.put);
  l.put("deep/.env", "KEY=3\n");
  rmSync(join(l.src, ".git"), { recursive: true });
  standIn(
    l,
    "btrfs",
    `[ "$1 $2" = "subvolume snapshot" ] && mkdir -p "$(dirname "$4")" && cp -a "$3" "$4"`,
  );
  l.ok("new", ".", "--name", "c", "--copy", "--backend", "btrfs");
  assert.match(readFileSync(join(l.root, "btrfs.log"), "utf8"), /^subvolume snapshot /);
  assert.equal(readFileSync(join(l.work, "a.txt"), "utf8"), "one\n");
  for (const path of [".env", "built/.env", "deep/.env"])
    assert.ok(!existsSync(join(l.work, path)), `${path} was handed over`);
});
