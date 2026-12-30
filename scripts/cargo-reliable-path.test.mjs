import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

const wrapper = new URL("./cargo-reliable.sh", import.meta.url).pathname;

function pathSeenByCargo(t, system) {
  const directory = mkdtempSync(join(tmpdir(), "cargo-reliable-path-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  for (const [name, line] of [
    ["uname", `echo ${system}`],
    ["cargo", 'printf "%s" "$PATH"'],
  ]) {
    writeFileSync(join(directory, name), `#!/bin/bash\n${line}\n`);
    chmodSync(join(directory, name), 0o755);
  }
  const given = `${directory}:${process.env.PATH}`;
  const result = spawnSync("bash", [wrapper, "--version"], {
    encoding: "utf8",
    env: { ...process.env, PATH: given, HSM_BUILD_QUEUE_DIR: join(directory, "queue") },
    timeout: 10_000,
  });
  assert.equal(result.status, 0, result.stderr);
  return { given, seen: result.stdout };
}

// GitHub's Linux image keeps its own older Node in /usr/local/bin.
test("Linux keeps the caller's pinned tools ahead of /usr/local/bin", (t) => {
  const { given, seen } = pathSeenByCargo(t, "Linux");
  assert.equal(seen, given);
});

test("macOS still finds Homebrew tools first", (t) => {
  const { given, seen } = pathSeenByCargo(t, "Darwin");
  assert.ok(seen.startsWith("/opt/homebrew/bin:/usr/local/bin:"), seen);
  assert.ok(seen.endsWith(given), seen);
});
