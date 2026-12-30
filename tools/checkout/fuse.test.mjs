// A Linux with no `mount_nfs`: a Git folder still opens without a copy, by FUSE.
// Build first: blood build -o checkout && node --test fuse.test.mjs
import assert from "node:assert/strict";
import { existsSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { lab } from "./lab.mjs";

const only =
  process.platform !== "linux" || !existsSync("/dev/fuse") || existsSync("/sbin/mount_nfs");
const fused = (at) => readFileSync("/proc/self/mounts", "utf8").includes(` ${at} fuse.checkout `);

test("a Git folder opens by FUSE, and nothing is copied", { skip: only }, (t) => {
  const big = "x".repeat(3_000_000);
  const l = lab(t, { a: "one\n", "d/b": "two\n", big });
  assert.match(l.ok("new", ".", "--name", "c"), /c  <-/);
  assert.ok(fused(l.work), "not mounted by FUSE");
  // The private folder is what takes writes: no file of the source is in it.
  const upper = join(l.root, "state/c/upper");
  const files = () =>
    readdirSync(upper, { recursive: true }).filter(
      (p) => !p.startsWith(".git") && statSync(join(upper, p)).isFile(),
    );
  assert.deepEqual(files(), []);
  assert.equal(readFileSync(join(l.work, "big"), "utf8"), big);
  assert.equal(readFileSync(join(l.work, "d/b"), "utf8"), "two\n");
  assert.deepEqual(files(), [], "reading copied");

  writeFileSync(join(l.work, "a"), "changed\n");
  writeFileSync(join(l.work, "new"), "n\n");
  rmSync(join(l.work, "d/b"));
  assert.deepEqual(files().sort(), ["a", "new"]);
  assert.equal(l.ok("diff", "c"), "M\ta\nD\td/b\nA\tnew");

  // After the server dies, the next command mounts it again.
  const { pid } = JSON.parse(l.ok("--json", "serve", "status"));
  process.kill(pid, "SIGKILL");
  assert.equal(l.ok("diff", "c"), "M\ta\nD\td/b\nA\tnew");
  assert.ok(fused(l.work));
  assert.equal(readFileSync(join(l.work, "a"), "utf8"), "changed\n");
  l.ok("apply", "c");
  assert.equal(l.has("a"), "changed\n");
  l.ok("rm", "c");
  assert.ok(!fused(l.work) && !existsSync(l.work));
});
