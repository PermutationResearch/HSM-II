// `bench` and `tune`. They measure for seconds.

import assert from "node:assert/strict";
import { chmodSync, existsSync, mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";

import { lab } from "./lab.mjs";

const left = (dir) => (existsSync(dir) ? readdirSync(dir) : []);

test("bench reads and writes on a disk and on a mount, and leaves nothing", (t) => {
  const l = lab(t, { a: "one\n" });
  const scratch = join(l.root, "scratch");
  mkdirSync(scratch);
  const got = JSON.parse(l.ok("--json", "bench", scratch));
  assert.equal(got.file_bytes, 33554432);
  assert.deepEqual(
    got.results.map((r) => r.name),
    ["sequential_read", "sequential_write", "random_read", "random_write"],
  );
  for (const r of got.results)
    for (const side of [r.disk, r.ovnfs]) assert.ok(side.bytes > 0 && side.iops > 0, r.name);
  assert.deepEqual(left(scratch), []);
  assert.equal(l.ok("ls"), "");
  assert.match(l.run("bench", l.env.CHECKOUTS_DIR).stderr, /outside it/);
});

test("tune tries settings on mounts of its own and changes nothing unasked", (t) => {
  const l = lab(t, { a: "one\n" });
  // A `cargo` that only takes a moment: what is timed is the command.
  const bin = join(l.root, "bin");
  mkdirSync(bin);
  writeFileSync(join(bin, "cargo"), "#!/bin/sh\ntouch built\n");
  chmodSync(join(bin, "cargo"), 0o755);
  l.env.PATH = `${bin}:${process.env.PATH}`;
  l.env.XDG_CONFIG_HOME = join(l.root, "config");
  const project = join(l.root, "project");
  mkdirSync(join(project, "src"), { recursive: true });
  writeFileSync(join(project, "src/lib.rs"), "");
  const settings = join(l.env.XDG_CONFIG_HOME, "checkouts/settings");

  // The baseline is already the first FUSE trial on Linux. Count it only once.
  const proto = process.platform === "linux" ? "fuse" : "smb";
  const got = JSON.parse(
    l.ok("--json", "tune", "--proto", proto, "--runs", "1", "--project", project),
  );
  const expected = [
    [proto, ""],
    [proto, "256M"],
  ];
  if (process.platform !== "linux") expected.unshift(["nfs", ""]);
  assert.deepEqual(
    got.results.map((r) => [r.proto, r.memory]),
    expected,
  );
  assert.deepEqual(got.baseline, got.results[0]);
  assert.equal(got.baseline.result, "eligible");
  assert.ok(
    got.results.some((r) => r.proto === proto && r.balanced > 0),
    JSON.stringify(got),
  );
  assert.ok(!existsSync(settings));
  assert.equal(l.run("serve", "status").status, 1, "tune started your server");

  // Saying no, or nothing, changes nothing.
  l.ok("tune", "--proto", proto, "--runs", "1");
  assert.ok(!existsSync(settings));
  assert.match(l.run("tune", "--runs", "0").stderr, /1 to 9/);
  assert.match(l.run("tune", "--max-regression", "1").stderr, /less than 1/);
});
