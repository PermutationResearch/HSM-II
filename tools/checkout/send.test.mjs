// `send` to a machine without the program. `ssh` here is a stand-in that runs
// what it is given in a folder per machine name.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { remoteLab } from "./lab.mjs";

test("send puts the program on a machine that lacks it, and says so where it cannot", (t) => {
  const l = remoteLab(t, { a: "1\n" });
  // A far machine sees only the system's programs, so no `checkout` of ours.
  const ssh = join(l.root, "bin/ssh");
  writeFileSync(
    ssh,
    readFileSync(ssh, "utf8").replace("shift\nhost", "shift\nPATH=/usr/bin:/bin\nhost"),
  );
  const first = l.run("send", "far", "--name", "c");
  assert.equal(first.status, 0, first.stderr);
  assert.match(first.stderr, /put checkout on far/);
  const there = l.far("far", ".local/bin/checkout");
  assert.match(execFileSync(there, ["--version"], { encoding: "utf8" }), /\d+\.\d+/);
  const again = l.run("send", "c", "far:second");
  assert.doesNotMatch(again.stderr, /put checkout/);
  // Another kind of machine gets the files, and is told what it needs.
  writeFileSync(join(l.root, "bin/uname"), "#!/bin/sh\necho 'Plan9 pdp11'\n", { mode: 0o755 });
  writeFileSync(
    ssh,
    readFileSync(ssh, "utf8").replace("PATH=/usr/bin:/bin\n", `PATH=${l.root}/bin:/usr/bin:/bin\n`),
  );
  writeFileSync(
    join(l.root, "bin/uname"),
    "#!/bin/sh\ncase $PWD in */hosts/*) echo 'Plan9 pdp11' ;; *) exec /usr/bin/uname \"$@\" ;; esac\n",
  );
  const other = l.run("send", "c", "old");
  assert.equal(other.status, 0, other.stderr);
  assert.match(other.stderr, /old has no checkout and is Plan9 pdp11/);
  assert.ok(!existsSync(l.far("old", ".local/bin/checkout")));
  assert.equal(readFileSync(l.far("old", "agent-checkouts/c/a"), "utf8"), "1\n");
});

test("send, pull and push try again when the connection closes before they did anything", (t) => {
  const l = remoteLab(t, { a: "1\n" });
  l.ok("new", ".", "--name", "c", "--copy");
  const there = (path) => readFileSync(l.far("far", join("there", path)), "utf8");
  l.drop("before", "before");
  l.ok("send", "c", "far:there", "--copy");
  assert.equal(there("a"), "1\n");

  writeFileSync(join(l.work, "a"), "2\n");
  l.drop("before", "before");
  l.ok("push", "c");
  assert.equal(there("a"), "2\n");

  writeFileSync(l.far("far", "there/b"), "theirs\n");
  l.drop("before", "after");
  l.ok("pull", "c");
  assert.equal(readFileSync(join(l.work, "b"), "utf8"), "theirs\n");

  // What may run twice is run again even if it had started.
  writeFileSync(join(l.work, "a"), "3\n");
  l.drop("after", "-", "after");
  l.ok("push", "c");
  assert.equal(there("a"), "3\n");

  // Files that arrived are not sent twice: the folder is no longer empty.
  const from = l.asked();
  l.drop("-", "after");
  const sent = l.run("send", "c", "far:again", "--copy");
  assert.equal(sent.status, 1);
  assert.match(sent.stderr, /nothing was sent|closed by remote host/);
  assert.doesNotMatch(sent.stderr, /checkout-there|there already/);
  assert.equal(l.asked(), from + 2);

  // One that stays unreachable is given up on, with what `ssh` said.
  l.drop("before", "before", "before", "before", "before", "before");
  const given = l.run("push", "c");
  assert.equal(given.status, 1);
  assert.match(given.stderr, /on far: Connection to far closed by remote host\./);
});

test("send reports a local archive failure even when the receiver succeeds", (t) => {
  const l = remoteLab(t, { a: "one\n" });
  l.ok("new", ".", "--copy", "--name", "c");
  // Deliver a valid archive, then simulate a late error from the sender.
  writeFileSync(
    join(l.root, "bin/tar"),
    '#!/bin/sh\ncase "$1" in\n  -C) /usr/bin/tar "$@" && echo sender-failed >&2; exit 1 ;;\n  *) exec /usr/bin/tar "$@" ;;\nesac\n',
    { mode: 0o755 },
  );
  const sent = l.run("send", "c", "far:there", "--copy");
  assert.equal(sent.status, 1);
  assert.match(sent.stderr, /sender-failed/);
  assert.equal(readFileSync(l.far("far", "there/a"), "utf8"), "one\n");
});
