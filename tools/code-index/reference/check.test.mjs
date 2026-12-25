// The reference checker agrees with code-index on a small checkout, and the
// compare script fails when a stored hash is wrong.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  mkdirSync,
  mkdtempSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, "../../..");
const bin =
  process.env.CODE_INDEX_BIN ??
  join(repo, "target/release/code-index");

test("reference checker matches code-index and fails on a wrong grep line", () => {
  execFileSync("bash", [join(here, "build.sh")], { stdio: "inherit" });
  const dir = mkdtempSync(join(tmpdir(), "code-index-ref-"));
  try {
    const root = join(dir, "checkout");
    mkdirSync(join(root, "src"), { recursive: true });
    writeFileSync(join(root, "src/lib.rs"), "fn main() {\n    let ready = true;\n}\n");
    writeFileSync(join(root, ".gitignore"), "skip-me.txt\n");
    writeFileSync(join(root, "skip-me.txt"), "fn main ignored\n");
    writeFileSync(join(root, ".env"), "SECRET=1\n");
    execFileSync("git", ["init", "-q"], { cwd: root });
    const checked = spawnSync(
      "bash",
      [join(here, "check.sh"), "--root", root, "--bin", bin],
      { encoding: "utf8" },
    );
    assert.equal(checked.status, 0, checked.stderr + checked.stdout);
    assert.match(checked.stdout, /matched 2 files/);

    const fake = join(dir, "wrong-index");
    writeFileSync(
      fake,
      `#!/bin/sh
# Answers every grep with a line code-index would not print.
for arg in "$@"; do
  if [ "$arg" = grep ]; then echo 'src/lib.rs:1:wrong'; exit 0; fi
done
exec "${bin}" "$@"
`,
    );
    execFileSync("chmod", ["755", fake]);
    const drifted = spawnSync(
      "bash",
      [join(here, "check.sh"), "--root", root, "--bin", fake],
      { encoding: "utf8" },
    );
    assert.notEqual(drifted.status, 0);
    assert.match(drifted.stderr, /grep lines differ/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
