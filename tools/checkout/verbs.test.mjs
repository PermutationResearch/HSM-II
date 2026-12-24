// The spellings `ovnfs` has for what `checkout` does under other names too.
// Build first: blood build -o checkout && node --test verbs.test.mjs
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { lab } from "./lab.mjs";

test("snap --wait, diff CHECKOUT SNAPSHOT, and fork --name -m", (t) => {
  const l = lab(t, { a: "one\n" });
  l.ok("new", ".", "--name", "c", "--copy");
  writeFileSync(join(l.work, "a"), "two\n");
  assert.equal(l.ok("snap", "c", "--wait"), "1");
  writeFileSync(join(l.work, "b"), "new\n");
  assert.equal(l.ok("diff", "c", "1"), l.ok("diff", "c", "--since", "1"));
  assert.doesNotMatch(l.ok("diff", "c", "1"), /\ba$/m);
  assert.match(l.ok("fork", "c", "--name", "d", "-m", "before trying"), /^d  <-  c/);
  assert.match(l.ok("ls", "c"), /before trying/);
  assert.equal(readFileSync(join(l.work, "../d/b"), "utf8"), "new\n");
});

test("status, start, restart and stop speak for the server", (t) => {
  const l = lab(t, { a: "one\n" });
  l.cleanup.push(() => l.run("stop"));
  assert.equal(l.run("status").status, 1);
  assert.match(l.ok("start"), /serving on 127\.0\.0\.1:/);
  const first = JSON.parse(l.ok("--json", "status")).pid;
  l.ok("restart");
  assert.notEqual(JSON.parse(l.ok("--json", "status")).pid, first);
  l.ok("stop");
  assert.equal(l.run("status").status, 1);
});
