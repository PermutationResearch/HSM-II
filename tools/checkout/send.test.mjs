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
