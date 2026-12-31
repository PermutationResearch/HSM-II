// Exercise the actual shell entry point with a recording guard and no provider.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  copyFileSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

test("a new shell tab can use preview OMP inside either Blood guard", (t) => {
  const home = realpathSync(mkdtempSync(join(tmpdir(), "blood launch ")));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const bin = join(home, "preview/bin");
  const preview = join(home, "preview/omp-blood-privacy");
  const installed = join(home, ".local/share/omp-blood-privacy");
  mkdirSync(bin, { recursive: true });
  const wrapper = join(bin, "omp");
  copyFileSync(join(import.meta.dirname, "preview-omp.sh"), wrapper);
  copyFileSync(join(import.meta.dirname, "blood-omp.yml"), join(bin, "blood-omp.yml"));
  for (const root of [installed, preview]) {
    mkdirSync(join(root, "originals"), { recursive: true });
    writeFileSync(join(root, "originals/omp-19.8.14"), "");
    writeFileSync(
      join(root, "guard.py"),
      `import json, os, sys
from pathlib import Path
files = os.environ["PI_CONFIG_FILES"].split(":")
print(json.dumps([str(Path(__file__).resolve().parent), sys.argv[1:], files,
    Path(files[-1]).read_text() if len(files) > 1 else ""]))
`,
    );
  }
  const run = (session, ...args) =>
    JSON.parse(
      execFileSync("/bin/sh", [wrapper, ...args], {
        env: {
          HOME: home,
          OMP_BLOOD_RUN: session,
          PI_CONFIG_FILES: "existing.yml",
          PATH: "/usr/bin:/bin",
        },
      }),
    );
  const settings = readFileSync(join(import.meta.dirname, "blood-omp.yml"), "utf8");
  assert.match(settings, /^mcp:\n  shared: false$/m);
  const args = ["--print", "--mode", "json", "one prompt with spaces"];
  for (const root of [installed, preview]) {
    assert.deepEqual(run(join(root, "run/session-test"), "--mode", "rpc"), [
      root,
      ["omp-19.8.14", "--mode", "rpc"],
      ["existing.yml", join(bin, "blood-omp.yml")],
      settings,
    ]);
    assert.deepEqual(run(join(root, "run/session-test"), ...args), [
      root,
      ["omp-19.8.14", ...args],
      ["existing.yml", join(bin, "blood-omp.yml")],
      settings,
    ]);
  }
  assert.deepEqual(run("", "--version"), [
    preview,
    ["omp-19.8.14", "--version"],
    ["existing.yml"],
    "",
  ]);
});
