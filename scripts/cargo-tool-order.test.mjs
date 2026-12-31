import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import test from "node:test";

const wrapper = new URL("./cargo-reliable.sh", import.meta.url).pathname;

// Cargo passes its PATH on to every program a Rust test starts.
test("on Linux Cargo keeps the caller's tools first, such as the Node version CI pins", (t) => {
  const directory = mkdtempSync(join(tmpdir(), "cargo-tool-order-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  writeFileSync(join(directory, "cargo"), '#!/bin/bash\nprintf "%s" "$PATH"\n', { mode: 0o755 });
  const given = [directory, process.env.PATH].join(delimiter);
  const result = spawnSync("bash", [wrapper, "--version"], {
    encoding: "utf8",
    env: {
      ...process.env,
      OSTYPE: "linux-gnu",
      PATH: given,
      HSM_CARGO_TARGET_DIR: join(directory, "target"),
    },
    timeout: 10_000,
  });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout, given);
});
