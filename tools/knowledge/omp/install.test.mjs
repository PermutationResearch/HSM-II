import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import assert from "node:assert/strict";
import test from "node:test";

test("installed adapter uses pinned Node and leaves existing OMP discovery untouched", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "omp install '"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  // Not /bin/echo: on Linux it answers --version with its own version.
  const launcher = join(dir, "launcher");
  writeFileSync(launcher, "#!/bin/sh\nprintf '%s\\n' \"$*\"\n", { mode: 0o755 });
  const env = { HOME: dir, PATH: "/usr/bin:/bin", BLOOD_OMP_LAUNCHER: launcher };
  const root = join(dir, ".blood-knowledge", "omp");
  for (let i = 0; i < 2; i++) {
    execFileSync(process.execPath, [join(import.meta.dirname, "..", "install.mjs"), dir], { env });
    assert.equal(
      execFileSync(join(root, "blood-omp"), ["--version"], { env, encoding: "utf8" }),
      "--version\n",
    );
    for (const file of [
      "tool-policy.js",
      "compact.js",
      "project-prefix.js",
      "composer.js",
      "blood-key.js",
      "blood-omp.mjs",
    ]) {
      assert.deepEqual(
        readFileSync(join(root, file)),
        readFileSync(join(import.meta.dirname, file)),
      );
    }
  }
});
